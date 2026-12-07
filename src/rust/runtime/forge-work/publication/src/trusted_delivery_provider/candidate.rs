use std::collections::BTreeMap;

use serde_json::{json, Value};
use uuid::Uuid;

use crate::external_review::{ExternalSourceIntegration, EXTERNAL_DIFF_FLAGS};

use crate::publication::artifact_identity::VerificationPolicySnapshot;
use crate::publication::ci_contract::SCOPED_PROFILE;
use crate::publication::durable_files::{durable_json, read_private};
use crate::publication::external_identity::{ci_policy_body, ExternalCandidateIdentityProvider};
use crate::publication::identity_contract::content_policy_path;
use crate::publication::identity_store::{
    persist_identity_snapshot_bounded, read_identity_snapshot, read_identity_snapshot_bounded,
};
use crate::publication::publication_clients::artifact_guard;
use crate::publication::trusted_delivery::{
    canonical_bytes, contract_for_config, gate_ref, jenkins_gate_manifest, protected_delivery_gate,
    protected_delivery_gate_for, sha, validate_branch_name, validate_uid, DeliveryError,
    DeliveryResult, RequireLease, SourceArtifactRejected, ARTIFACT_REJECTION_CODES,
};

use super::*;

impl TrustedDeliveryPort {
    pub fn prepare_candidate(
        &mut self,
        request: &Value,
        require_lease: &RequireLease,
    ) -> DeliveryResult<Value> {
        let directory = self.directory(request)?;
        let result_path = directory.join("prepared.json");
        let protocol = request["identity_protocol"].as_str().unwrap_or("legacy-v1");
        if protocol != "legacy-v1" && protocol != "content-v2" {
            return value_error("Unknown source identity protocol");
        }
        if protocol == "content-v2" && self.identities.is_none() {
            return value_error("Content identity provider is not selected");
        }
        let requested_branch = match request.get("source_branch") {
            None | Some(Value::Null) => None,
            Some(value) => Some(validate_branch_name(value.as_str().unwrap_or_default())?),
        };
        let mut intended = json!({
            "workflow_id": request["workflow_id"],
            "project_alias": request["project_alias"],
            "source_task_id": request["source_task_id"],
            "source_assignment_id": request["source_assignment_id"],
            "source_sha256": request["source_sha256"],
            "base_revision": request["base_revision"],
            "candidate_commit": request["candidate_commit"],
            "candidate_tree": request["candidate_tree"],
            "source_branch": requested_branch,
        });
        if protocol == "content-v2" {
            intended["identity_protocol"] = json!(protocol);
        }
        let identity = sha256_hex(&canonical_bytes(&intended));
        if result_path.exists() {
            let previous = parse_json(&read_private(&result_path, 65536, Some(self.owner))?)?;
            if previous["intent_sha256"].as_str() != Some(identity.as_str()) {
                return value_error("Prepared candidate replay conflict");
            }
            if protocol == "content-v2" {
                let record =
                    read_identity_snapshot(&directory.join("identity-manifest.json"), self.owner)?;
                ExternalCandidateIdentityProvider::validate_snapshot(
                    &record["snapshot"],
                    &previous["candidate"]["content_identity"],
                )?;
                if record["intent_sha256"].as_str() != Some(identity.as_str())
                    || record["reference"] != previous["candidate"]["content_identity"]
                {
                    return value_error("Saved content preparation binding changed");
                }
            }
            return Ok(previous["candidate"].clone());
        }
        require_lease()?;
        let project_alias = request["project_alias"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        let project = self.config.projects[&project_alias].clone();
        let remote = format!("https://github.com/{}.git", project.repository);
        let repository = directory.join("quarantine");
        if !repository.exists() {
            self.git(
                None,
                &["init", "--bare", &repository.to_string_lossy()],
                None,
                None,
                45.0,
            )?;
        } else if repository
            .symlink_metadata()
            .map(|meta| meta.file_type().is_symlink())
            .unwrap_or(false)
        {
            return value_error("Unsafe Git quarantine");
        }
        // The author artifact remains immutable. Freeze the
        // trusted integration separately, before any content
        // snapshot, import, review or CI effect. A retry must
        // not silently select newer main for the same action.
        let integration_path = directory.join("integration.json");
        let mut frozen: Option<ExternalSourceIntegration> = None;
        let expected: String;
        if integration_path.exists() {
            let saved = read_identity_snapshot_bounded(&integration_path, 4096, self.owner)?;
            let keys: Vec<&str> = match saved.as_object() {
                Some(map) => map.keys().map(String::as_str).collect(),
                None => return value_error("Prepared integration replay conflict"),
            };
            if keys.len() != 2
                || !keys.contains(&"intent_sha256")
                || !keys.contains(&"integration")
                || saved["intent_sha256"].as_str() != Some(identity.as_str())
            {
                return value_error("Prepared integration replay conflict");
            }
            let integration = ExternalSourceIntegration::from_value(&saved["integration"])
                .map_err(DeliveryError::value)?;
            expected = integration.integration_base.clone();
            frozen = Some(integration);
        } else if protocol == "content-v2" && directory.join("identity-manifest.json").exists() {
            // Resume pre-upgrade preparation without
            // retargeting its snapshot.
            let prior =
                read_identity_snapshot(&directory.join("identity-manifest.json"), self.owner)?;
            if prior["intent_sha256"].as_str() != Some(identity.as_str()) {
                return value_error("Prepared content replay conflict");
            }
            expected = sha(prior["integration_base"].as_str().unwrap_or_default())?;
        } else {
            expected = self.source_head(&project_alias)?;
        }
        let authored_base = sha(request["base_revision"].as_str().unwrap_or_default())?;
        let raw = sha(request["candidate_commit"].as_str().unwrap_or_default())?;
        let claimed_original = sha(request["candidate_tree"].as_str().unwrap_or_default())?;
        let mut claimed_tree = claimed_original.clone();
        self.git(
            Some(&repository),
            &[
                "-c",
                "credential.helper=!/usr/bin/gh auth git-credential",
                "fetch",
                "--quiet",
                "--no-tags",
                "--no-recurse-submodules",
                "--",
                &remote,
                &expected,
                &raw,
                &authored_base,
            ],
            None,
            None,
            45.0,
        )?;
        require_lease()?;
        let tree_arg = format!("{raw}^{{tree}}");
        if self.git_text(
            Some(&repository),
            &["rev-parse", &tree_arg],
            None,
            None,
            45.0,
        )? != claimed_tree
        {
            return value_error("Author candidate tree mismatch");
        }
        for descendant in [&raw, &expected] {
            let merged_base = self.git_text(
                Some(&repository),
                &["merge-base", "--all", &authored_base, descendant],
                None,
                None,
                45.0,
            )?;
            if merged_base != authored_base {
                return value_error(
                    "Author candidate and trusted main must descend from the supplied base",
                );
            }
        }
        let mut prepared_tree = claimed_tree.clone();
        if expected != authored_base {
            // --stdin reports clean/conflicted status inside
            // the bounded output; a command/transport error
            // is never mistaken for a source conflict.
            let merged = self.git(
                Some(&repository),
                &[
                    "-c",
                    "core.hooksPath=/dev/null",
                    "merge-tree",
                    "--write-tree",
                    "--stdin",
                    "--no-messages",
                ],
                Some(format!("{expected} {raw}\n").as_bytes()),
                None,
                45.0,
            )?;
            let pieces: Vec<&[u8]> = merged.split(|byte| *byte == 0).collect();
            if pieces.len() < 3 || (pieces[0] != b"0" && pieces[0] != b"1") {
                return value_error("Malformed trusted merge observation");
            }
            prepared_tree = sha(std::str::from_utf8(pieces[1]).unwrap_or_default())?;
            if pieces[0] == b"0" {
                if frozen.is_some() {
                    return value_error("Frozen clean integration can no longer be reproduced");
                }
                return Ok(json!({
                    "status": "main_changed",
                    "expected_main": expected,
                    "reason": "source_conflict",
                }));
            }
            if pieces.len() != 4
                || pieces[0] != b"1"
                || pieces[1] != prepared_tree.as_bytes()
                || !pieces[2].is_empty()
                || !pieces[3].is_empty()
            {
                return value_error("Ambiguous trusted merge observation");
            }
        }
        let integration = ExternalSourceIntegration {
            prepare_action_id: request["action_id"]
                .as_str()
                .unwrap_or_default()
                .to_string(),
            source_base_revision: authored_base.clone(),
            source_candidate_commit: raw.clone(),
            source_candidate_tree: claimed_original.clone(),
            integration_base: expected.clone(),
            candidate_tree: prepared_tree.clone(),
        };
        if let Some(frozen) = &frozen {
            if *frozen != integration {
                return value_error("Frozen source integration changed");
            }
        }
        require_lease()?;
        persist_identity_snapshot_bounded(
            &integration_path,
            &json!({"intent_sha256": identity, "integration": integration.to_value()}),
            4096,
            self.owner,
        )
        .map_err(|error| DeliveryError::value(identity_store_message(error)))?;
        claimed_tree = prepared_tree;
        let listing = self.git(
            Some(&repository),
            &["ls-tree", "-r", "-z", "--full-tree", &claimed_tree],
            None,
            None,
            45.0,
        )?;
        let mut files: BTreeMap<String, Value> = BTreeMap::new();
        let mut total: usize = 0;
        let mut rejections: Vec<(String, String)> = Vec::new();
        let mut rejected_count: i64 = 0;
        let records: Vec<&[u8]> = listing.split(|byte| *byte == 0).collect();
        for (index, record) in records.iter().enumerate() {
            if record.is_empty() {
                continue;
            }
            if index % 32 == 0 {
                require_lease()?;
            }
            let scope_error = "Links and submodules are outside external delivery scope";
            let Some(tab) = record.iter().position(|byte| *byte == b'\t') else {
                return value_error(scope_error);
            };
            let descriptor = std::str::from_utf8(&record[..tab]).unwrap_or_default();
            let path_bytes = &record[tab + 1..];
            let parts: Vec<&str> = descriptor
                .split(' ')
                .filter(|part| !part.is_empty())
                .collect();
            if parts.len() != 3 {
                return value_error(scope_error);
            }
            let (mode, kind, blob) = (parts[0], parts[1], parts[2]);
            let name = match std::str::from_utf8(path_bytes) {
                Ok(name) => name.to_string(),
                Err(_) => return value_error(scope_error),
            };
            if kind != "blob"
                || (mode != "100644" && mode != "100755")
                || index >= 20000
                || path_bytes.len() > 1024
                || name.chars().any(|ch| (ch as u32) < 32)
                || name.starts_with('/')
                || name.split('/').any(|part| matches!(part, "" | "." | ".."))
            {
                return value_error(scope_error);
            }
            let data = self.git(
                Some(&repository),
                &["cat-file", "blob", blob],
                None,
                None,
                45.0,
            )?;
            total += data.len();
            if total > 256 * 1024 * 1024 {
                return value_error("External source exceeds checkout bounds");
            }
            match artifact_guard(&name, &data) {
                Ok(()) => {
                    files.insert(name, json!([mode, blob]));
                }
                Err(error) => {
                    let code = error.code().to_string();
                    if !ARTIFACT_REJECTION_CODES.contains(&code.as_str()) {
                        return Err(DeliveryError::Publication(error));
                    }
                    rejected_count += 1;
                    if rejections.len() < 32 {
                        rejections.push((name, code));
                    }
                }
            }
        }
        if rejected_count > 0 {
            let rejected = SourceArtifactRejected::new(
                &raw,
                &integration.source_candidate_tree,
                &claimed_tree,
                rejections,
                rejected_count,
            )
            .map_err(DeliveryError::value)?;
            return Err(DeliveryError::Artifacts(Box::new(rejected)));
        }
        let base_tree = self.git_text(
            Some(&repository),
            &["rev-parse", &format!("{expected}^{{tree}}")],
            None,
            None,
            45.0,
        )?;
        let clean = if base_tree == claimed_tree {
            expected.clone()
        } else {
            let epoch: i64 = self
                .git_text(
                    Some(&repository),
                    &["show", "-s", "--format=%ct", &expected],
                    None,
                    None,
                    45.0,
                )?
                .parse::<i64>()
                .unwrap_or_default()
                + 1;
            let mut env = self.env.clone();
            env.push(("GIT_AUTHOR_DATE".to_string(), format!("@{epoch} +0000")));
            env.push(("GIT_COMMITTER_DATE".to_string(), format!("@{epoch} +0000")));
            self.git_text(
                Some(&repository),
                &["commit-tree", &claimed_tree, "-p", &expected],
                Some(
                    format!(
                        "Verified Forge workflow {}\n",
                        request["workflow_id"].as_str().unwrap_or_default()
                    )
                    .as_bytes(),
                ),
                Some(&env),
                45.0,
            )?
        };
        let (resolved_source_branch, branch_scope) = if raw == authored_base
            && clean == expected
            && matches!(requested_branch.as_deref(), None | Some("main"))
        {
            (Some("main".to_string()), "main".to_string())
        } else {
            self.resolve_branch_scope(
                &repository,
                &remote,
                &expected,
                &raw,
                &clean,
                requested_branch.as_deref(),
                require_lease,
            )?
        };
        let contract = contract_for_config(&self.config)?;
        let identity_path = directory.join("identity-manifest.json");
        let mut content_reference: Option<Value> = None;
        let (source_digest, helper_digest, gate);
        let mut gate_changes: Vec<Value> = Vec::new();
        if protocol == "content-v2" && identity_path.exists() {
            let record = read_identity_snapshot(&identity_path, self.owner)?;
            content_reference = Some(record["reference"].clone());
            let reference = content_reference.clone().unwrap();
            ExternalCandidateIdentityProvider::validate_snapshot(&record["snapshot"], &reference)?;
            if record["intent_sha256"].as_str() != Some(identity.as_str())
                || record["candidate_commit"].as_str() != Some(clean.as_str())
                || record["candidate_tree"].as_str() != Some(claimed_tree.as_str())
                || record["integration_base"].as_str() != Some(expected.as_str())
                || record["branch_scope"].as_str() != Some(branch_scope.as_str())
                || record["profile"].as_str() != Some(contract.profile.as_str())
            {
                return value_error("Persisted content preparation cannot be retargeted");
            }
            let identities = self.identities.as_mut().unwrap();
            let current = identities.artifacts.acquire(repository.as_path(), &clean)?;
            let current_base = identities
                .artifacts
                .acquire(repository.as_path(), &expected)?;
            if current.artifact_id() != reference["artifact_id"].as_str().unwrap_or_default()
                || current_base.artifact_id()
                    != reference["base_artifact_id"].as_str().unwrap_or_default()
            {
                return value_error("Persisted source content changed");
            }
            let transport = record["legacy_transport"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            if transport.len() != 3 {
                return value_error("Persisted content preparation cannot be retargeted");
            }
            source_digest = transport[0].as_str().unwrap_or_default().to_string();
            helper_digest = transport[1].as_str().unwrap_or_default().to_string();
            gate = transport[2].as_str().unwrap_or_default().to_string();
            if sha256_hex(&read_private(
                &self.config.verifier,
                crate::publication::trusted_delivery::verifier_maximum(
                    &self.config.verification_profile,
                ),
                Some(0),
            )?) != helper_digest
            {
                return value_error(
                    "Frozen verification executor changed; create a new generation",
                );
            }
            let policy_snapshot = VerificationPolicySnapshot::parse_dict(&reference["policy"])
                .map_err(DeliveryError::value)?;
            let policy = policy_snapshot.to_dict()["policy"].clone();
            let plan = contract.plan(&branch_scope).map_err(DeliveryError::value)?;
            let mut expected_policy = ci_policy_body(&plan, &helper_digest)?;
            expected_policy["protected_artifact_id"] = policy["protected_artifact_id"].clone();
            if policy != expected_policy {
                return value_error("Frozen CI policy requires a new generation");
            }
            gate_changes = record["protected_gate_changes"]
                .as_array()
                .cloned()
                .unwrap_or_default();
        } else {
            let scoped = contract.profile == SCOPED_PROFILE
                || crate::publication::ci_phases::is_event_profile(&contract.profile);
            let (source, helper, gate_value) = jenkins_gate_manifest(
                &self.config,
                &files,
                if scoped {
                    Some(branch_scope.as_str())
                } else {
                    None
                },
                false,
            )?;
            source_digest = source;
            helper_digest = helper;
            gate = gate_value;
            if protocol == "content-v2" {
                let plan = contract.plan(&branch_scope).map_err(DeliveryError::value)?;
                let policy_body = ci_policy_body(&plan, &helper_digest)?;
                let generation = Uuid::parse_str(request["action_id"].as_str().unwrap_or_default())
                    .map_err(|_| DeliveryError::value("Invalid delivery UUID".to_string()))?;
                let profile = contract.profile.clone();
                let (snapshot, reference) = self.identities.as_mut().unwrap().prepare(
                    repository.as_path(),
                    &clean,
                    &expected,
                    &policy_body,
                    generation,
                    &|path: &str| {
                        content_policy_path(path, |name| protected_delivery_gate(name, &profile))
                    },
                )?;
                content_reference = Some(reference);
                let entry_map = |manifest: &Value| -> BTreeMap<String, Value> {
                    manifest["files"]
                        .as_array()
                        .cloned()
                        .unwrap_or_default()
                        .into_iter()
                        .map(|entry| {
                            (
                                entry["path"].as_str().unwrap_or_default().to_string(),
                                entry,
                            )
                        })
                        .collect()
                };
                let before = entry_map(&snapshot["base_artifact"]);
                let after = entry_map(&snapshot["artifact"]);
                let mut paths: Vec<&String> = before.keys().chain(after.keys()).collect();
                paths.sort();
                paths.dedup();
                for path in paths {
                    if before.get(path) != after.get(path)
                        && content_policy_path(path, |name| protected_delivery_gate(name, &profile))
                    {
                        gate_changes.push(json!({
                            "path": path,
                            "finding_id": format!("gate-{}", &sha256_hex(path.as_bytes())[..16]),
                        }));
                    }
                }
                require_lease()?;
                persist_identity_snapshot_bounded(
                    &identity_path,
                    &json!({
                        "intent_sha256": identity,
                        "candidate_commit": clean,
                        "candidate_tree": claimed_tree,
                        "integration_base": expected,
                        "branch_scope": branch_scope,
                        "scope": {
                            "workflow_id": request["workflow_id"],
                            "project_alias": request["project_alias"],
                            "source_task_id": request["source_task_id"],
                            "source_assignment_id": request["source_assignment_id"],
                            "source_sha256": request["source_sha256"],
                        },
                        "profile": contract.profile,
                        "snapshot": snapshot,
                        "reference": content_reference,
                        "legacy_transport": [source_digest, helper_digest, gate],
                        "protected_gate_changes": gate_changes,
                    }),
                    crate::publication::identity_store::MAX_SNAPSHOT_BYTES,
                    self.owner,
                )
                .map_err(|error| DeliveryError::value(identity_store_message(error)))?;
            }
        }
        require_lease()?;
        let reference = format!(
            "refs/forge/external-candidates/{}",
            request["action_id"].as_str().unwrap_or_default()
        );
        self.git(
            Some(&repository),
            &["update-ref", &reference, &clean],
            None,
            None,
            45.0,
        )?;
        let bundle = directory.join("candidate.bundle");
        self.git(
            Some(&repository),
            &["bundle", "create", &bundle.to_string_lossy(), &reference],
            None,
            None,
            45.0,
        )?;
        // Git inherits its caller's umask; the trusted
        // private handoff does not.
        std::fs::set_permissions(&bundle, std::os::unix::fs::PermissionsExt::from_mode(0o600))
            .map_err(|error| DeliveryError::value(error.to_string()))?;
        let canonical_repo = project.canonical_repo.clone();
        self.git(
            Some(&canonical_repo),
            &[
                "fetch",
                "--quiet",
                "--no-tags",
                "--no-write-fetch-head",
                "--",
                &bundle.to_string_lossy(),
                &format!("{reference}:{reference}"),
            ],
            None,
            None,
            45.0,
        )?;
        let mut diff_args: Vec<&str> = vec!["diff"];
        diff_args.extend(EXTERNAL_DIFF_FLAGS.iter().copied());
        diff_args.push(&expected);
        diff_args.push(&clean);
        let patch = self.git(Some(&repository), &diff_args, None, None, 45.0)?;
        let changed = self.git(
            Some(&repository),
            &[
                "diff",
                "--no-ext-diff",
                "--no-textconv",
                "--no-renames",
                "--name-only",
                "-z",
                &expected,
                &clean,
            ],
            None,
            None,
            45.0,
        )?;
        if protocol == "legacy-v1" {
            gate_changes = Vec::new();
            for path in changed.split(|byte| *byte == 0) {
                if path.is_empty() {
                    continue;
                }
                let name = String::from_utf8_lossy(path).into_owned();
                if protected_delivery_gate_for(&name, &contract) {
                    gate_changes.push(json!({
                        "path": name,
                        "finding_id": format!("gate-{}", &sha256_hex(path)[..16]),
                    }));
                }
            }
        }
        let mut result = json!({
            "candidate_commit": sha(&clean)?,
            "candidate_tree": claimed_tree,
            "integration_base": expected,
            "author_candidate_commit": raw,
            "source_branch": resolved_source_branch,
            "branch_scope": branch_scope,
            "diff_sha256": sha256_hex(&patch),
            "verification_profile": contract.profile,
            "gate_source_sha256": source_digest,
            "gate_manifest_sha256": gate,
            "protected_gate_changes": gate_changes,
            "no_change": clean == expected,
            "prepare_action_id": request["action_id"],
        });
        if expected != authored_base {
            result["source_integration"] = integration.to_value();
        }
        if let Some(reference) = &content_reference {
            result["content_identity"] = reference.clone();
            result["identity_protocol"] = json!("content-v2");
        }
        durable_json(
            &result_path,
            &json!({"intent_sha256": identity, "candidate": result}),
            0o600,
        )?;
        Ok(result)
    }
}

/// Exact public spool envelope; persisted DB/binding requests are a different shape.
/// The normal writer and the producer/host compatibility fixture share this formatter.
pub fn submission_request_record(
    request: &Value,
    plan: &crate::publication::ci_contract::CiGatePlan,
    branch_scope: &str,
    bundle_sha256: &str,
) -> DeliveryResult<Value> {
    let candidate_commit = sha(request["candidate_commit"].as_str().unwrap_or_default())?;
    let expected_main = sha(request["integration_base"].as_str().unwrap_or_default())?;
    crate::publication::trusted_delivery::digest(bundle_sha256)?;
    Ok(json!({
            "version": plan.result_version(),
            "action_id": validate_uid(request["action_id"].as_str().unwrap_or_default())?,
            "workflow_id": validate_uid(request["workflow_id"].as_str().unwrap_or_default())?,
            "project_alias": request["project_alias"],
            "candidate_commit": candidate_commit,
            "candidate_tree": sha(request["candidate_tree"].as_str().unwrap_or_default())?,
            "expected_main": expected_main,
            "branch_scope": branch_scope,
            "gate_manifest_sha256": gate_ref(request["gate_manifest_sha256"].as_str().unwrap_or_default())?,
            "bundle_sha256": bundle_sha256,
            "verification_profile": plan.profile,
            "correlation_id": validate_uid(request["correlation_id"].as_str().unwrap_or_default())?,
    }))
}
