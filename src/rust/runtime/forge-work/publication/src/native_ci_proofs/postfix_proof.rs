use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

use crate::native_ci_postfix::{NativeCiPostfix, NativePostfixEvidence, PostfixProofPort};
use crate::WorkError;
use serde_json::{json, Value};
use uuid::Uuid;

use crate::publication::ci_phases::EVENT_PROFILE;
use crate::publication::durable_files::read_private;
use crate::publication::publication_clients::{CommandExecutor, ProcessCommandExecutor};
use crate::publication::trusted_delivery::{
    jenkins_gate_manifest, native_action_ids, DeliveryConfig,
};
use crate::publication::verifier_parity::{RustAstPort, VerifierAstPort};

use super::*;

// ---------------------------------------------------------------------------
// NativePostfixProof

/// The post-fix proof scope.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativePostfixProofConfig {
    pub publication_path: PathBuf,
    pub state_root: PathBuf,
    pub worker_uid: u32,
    pub root_results: PathBuf,
}

impl NativePostfixProofConfig {
    pub fn new(
        publication_path: PathBuf,
        state_root: PathBuf,
        worker_uid: u32,
        root_results: PathBuf,
    ) -> Result<Self, String> {
        let valid = |path: &Path| {
            path.is_absolute()
                && !path
                    .components()
                    .any(|part| part == std::path::Component::ParentDir)
        };
        if !valid(&publication_path) || !valid(&state_root) || !valid(&root_results) {
            return Err("Invalid private post-fix proof scope".to_string());
        }
        Ok(Self {
            publication_path,
            state_root,
            worker_uid,
            root_results,
        })
    }
}

/// Deployment and failed-CI evidence for the M38 rescue.
pub struct NativePostfixProof {
    config: NativePostfixProofConfig,
    selector: ActivePublicationSelector,
    execute: std::cell::RefCell<ProcessCommandExecutor>,
    ast_port: Box<dyn VerifierAstPort>,
}

impl NativePostfixProof {
    pub fn new(config: NativePostfixProofConfig, selector: ActivePublicationSelector) -> Self {
        Self {
            config,
            selector,
            execute: std::cell::RefCell::new(ProcessCommandExecutor::default()),
            ast_port: Box::new(RustAstPort),
        }
    }

    pub(super) fn git(&self, repository: &Path, args: &[String]) -> Result<Vec<u8>, WorkError> {
        let mut argv: Vec<String> = vec![
            "/usr/bin/git".to_string(),
            "-c".to_string(),
            format!("safe.directory={}", repository.display()),
            "-c".to_string(),
            "core.fsmonitor=false".to_string(),
            "-C".to_string(),
            repository.display().to_string(),
        ];
        argv.extend(args.iter().cloned());
        let env: Vec<(String, String)> = [
            ("PATH", "/usr/bin:/bin"),
            ("HOME", "/nonexistent"),
            ("GIT_CONFIG_NOSYSTEM", "1"),
            ("GIT_CONFIG_GLOBAL", "/dev/null"),
            ("GIT_NO_REPLACE_OBJECTS", "1"),
        ]
        .iter()
        .map(|(key, value)| (key.to_string(), value.to_string()))
        .collect();
        self.execute
            .borrow_mut()
            .execute(&argv, &env, None, None, 20.0)
            .map_err(|error| WorkError::store(error.to_string()))
    }
}

impl PostfixProofPort for NativePostfixProof {
    fn acquire(
        &self,
        command: &NativeCiPostfix,
        task: &Value,
        review: &Value,
        workflow: &Value,
    ) -> Result<NativePostfixEvidence, WorkError> {
        let c = &self.config;
        let q = review;
        let local = |path: &Path| -> Result<Vec<u8>, WorkError> {
            read_private(path, 262144, Some(c.worker_uid)).map_err(WorkError::store)
        };
        let index_raw = local(
            &c.state_root
                .join("native-ci/reviews")
                .join(format!("{}.json", text(q, "review_id"))),
        )?;
        let index = strict(&index_raw)?;
        let index_keys: HashSet<&str> = index
            .as_object()
            .map(|object| object.keys().map(|key| key.as_str()).collect())
            .unwrap_or_default();
        if index_keys != HashSet::from(["version", "action_id"])
            || text(&index, "version") != NATIVE_VERSION
        {
            return Err(store("Wrong failed CI index"));
        }
        let action = Uuid::parse_str(text(&index, "action_id"))
            .map_err(|_| store("Wrong failed CI index"))?
            .to_string();
        let directory = c.state_root.join("native-ci/actions").join(&action);
        let binding_raw = local(&directory.join("native-binding.json"))?;
        let binding = strict(&binding_raw)?;
        let old = &binding["request"];
        let expected = json!({
            "owner_id": task["owner_id"],
            "project_alias": task["project_alias"],
            "task_id": text(task, "id"),
            "attempt_id": text(task, "latest_attempt_id"),
            "review_id": text(q, "review_id"),
            "workflow_id": text(workflow, "workflow_id"),
            "correlation_id": text(task, "correlation_id"),
        });
        let identity = json!({
            "owner_id": expected["owner_id"],
            "project_alias": expected["project_alias"],
            "task_id": expected["task_id"],
            "attempt_id": expected["attempt_id"],
            "review_id": expected["review_id"],
            "workflow_id": expected["workflow_id"],
            "correlation_id": expected["correlation_id"],
            "candidate_commit": old["candidate_commit"],
            "candidate_tree": old["candidate_tree"],
            "native_gate_manifest_sha256": binding["native_gate_manifest_sha256"],
        });
        let action_ids = native_action_ids(NATIVE_VERSION, &identity)
            .map_err(|error| WorkError::store(error.to_string()))?;
        let scope_matches = expected
            .as_object()
            .map(|object| object.iter().all(|(key, value)| &old[key] == value))
            .unwrap_or(false);
        if text(&binding, "version") != text(&index, "version")
            || binding["scope"] != expected
            || !scope_matches
            || text(old, "action_id") != action
            || !action_ids.iter().any(|id| id == &action)
            || text(old, "prepare_action_id")
                != Uuid::new_v5(&Uuid::parse_str(&action).unwrap(), b"candidate-bundle").to_string()
            || old["candidate_commit"] != q["candidate_commit"]
            || binding["native_gate_manifest_sha256"] != q["gate_manifest_sha256"]
            || old["integration_base"] != q["verification"]["integration_base"]
            || text(&binding, "verifier_sha256") != OLD_HELPER
        {
            return Err(store("Failed CI source binding changed"));
        }
        let observation_raw = local(&directory.join("observation.json"))?;
        let observation = strict(&observation_raw)?;
        let root_raw = root_read(&c.root_results.join(format!("{action}.json")), 262144)?;
        let root = strict(&root_raw)?;
        let digest = sha256_of(&root_raw);
        let receipt = &observation["receipt"];
        let failure = &q["verification"]["delivery_failure"];
        let build = &failure["build"];
        let build_matches = ["provider", "job", "action_id", "queue_id", "build_number"]
            .iter()
            .all(|key| build[*key] == receipt[*key]);
        let root_matches = [
            "action_id",
            "workflow_id",
            "candidate_commit",
            "candidate_tree",
            "gate_manifest_sha256",
            "verification_profile",
            "correlation_id",
        ]
        .iter()
        .all(|key| root[*key] == old[*key]);
        if text(&observation, "status") != "failed"
            || text(receipt, "check_receipt_sha256") != digest
            || receipt["cleanup_confirmed"].as_bool() != Some(true)
            || text(receipt, "failure") != "verification_unavailable"
            || text(&root, "status") != "failed"
            || root["cleanup_confirmed"].as_bool() != Some(true)
            || text(&root, "failure") != "verification_unavailable"
            || root["checks"] != json!([])
            || !root_matches
            || root["expected_main"] != old["integration_base"]
            || root["branch_scope"] != old["branch_scope"]
            || q["finish_receipt"]["outcome"]["retry_observation"]["stage_evidence_digest"]
                != json!(digest)
            || failure["tested_candidate"] != q["candidate_commit"]
            || failure["current_main"] != old["integration_base"]
            || !build_matches
            || text(&root, "log_sha256") != sha256_of(b"")
        {
            return Err(store("Failed CI cleanup or root receipt changed"));
        }
        let journal = strict(&local(&directory.join("jenkins.json"))?)?;
        if journal["post_started"].as_bool() != Some(true)
            || journal["queue_id"] != receipt["queue_id"]
        {
            return Err(store("Actual Jenkins submission proof missing"));
        }
        let guard = self.selector.acquire(&c.publication_path, c.worker_uid)?;
        let module = guard.module.clone();
        let pub_raw = root_read_default(&c.publication_path)?;
        let publication = strict(&pub_raw)?;
        let delivery_path = PathBuf::from(text(&publication, "jenkins_delivery_config"));
        let delivery_raw =
            read_private(&delivery_path, 65536, Some(c.worker_uid)).map_err(WorkError::store)?;
        let delivery_document = strict(&delivery_raw)?;
        let selected = DeliveryConfig::parse(&delivery_document)
            .map_err(|error| WorkError::store(error.to_string()))?;
        let expected_verifier_parent = Path::new("/opt/forge-ci").join(format!(
            "native-verifier-{}",
            &command.new_helper_sha256[..16]
        ));
        if text(&publication, "hosted_provider") != "jenkins"
            || text(&publication, "jenkins_verification_profile") != EVENT_PROFILE
            || publication
                .get("native_identity_protocol")
                .and_then(Value::as_str)
                .unwrap_or("legacy-v1")
                != "legacy-v1"
            || selected.verification_profile != EVENT_PROFILE
            || selected.owner != text(task, "owner_id")
            || selected.verifier.file_name().and_then(|name| name.to_str())
                != Some("verify-candidate.py")
            || selected.verifier.parent() != Some(expected_verifier_parent.as_path())
            || selected.results_root != c.root_results
        {
            return Err(store("New publication helper selection changed"));
        }
        let new_raw = root_read_default(&selected.verifier)?;
        let new_sha = sha256_of(&new_raw);
        if new_sha != command.new_helper_sha256 || new_sha == OLD_HELPER {
            return Err(store("Selected helper is not the deployed fix"));
        }
        let launcher = root_read_default(Path::new("/usr/local/libexec/forge-native-ci-check"))?;
        if sha256_of(&launcher) != new_sha {
            return Err(store(
                "Actual Jenkins launcher does not use the fixed helper",
            ));
        }
        let new_helper = analyze_helper(&new_raw, self.ast_port.as_ref())?;
        let baseline_path = module
            .parent()
            .and_then(Path::parent)
            .ok_or_else(|| store("Publication runtime is not immutable"))?
            .join("jenkins/verify-candidate.py");
        let baseline_raw = root_read_default(&baseline_path)?;
        let baseline = analyze_helper(&baseline_raw, self.ast_port.as_ref())?;
        if new_helper.normalized != baseline.normalized {
            return Err(store(
                "Selected helper differs from qualified runtime policy",
            ));
        }
        let root_config_raw = root_read_default(&new_helper.config_path)?;
        let root_config = strict(&root_config_raw)?;
        if text(&root_config, "verifier_sha256") != new_sha
            || text(&root_config, "verification_profile") != EVENT_PROFILE
        {
            return Err(store(
                "Actual root verifier config does not select the fixed helper",
            ));
        }
        let old_helper_path = Path::new("/opt/forge-ci")
            .join(format!("native-verifier-{}", &OLD_HELPER[..16]))
            .join("verify-candidate.py");
        let old_raw = root_read_default(&old_helper_path)?;
        if sha256_of(&old_raw) != OLD_HELPER {
            return Err(store("Historical helper proof changed"));
        }
        let old_helper = analyze_helper(&old_raw, self.ast_port.as_ref())?;
        let repository = c.state_root.join(text(q, "review_id")).join("repository");
        let repo_info = std::fs::symlink_metadata(&repository)
            .map_err(|_| store("Failed candidate repository is unavailable"))?;
        if repo_info.file_type().is_symlink() || !repo_info.is_dir() {
            return Err(store("Failed candidate repository is unavailable"));
        }
        let candidate = text(q, "candidate_commit");
        let tree_raw = self.git(
            &repository,
            &[
                "rev-parse".to_string(),
                "--verify".to_string(),
                format!("{candidate}^{{tree}}"),
            ],
        )?;
        if String::from_utf8_lossy(&tree_raw).trim() != text(old, "candidate_tree") {
            return Err(store("Failed candidate tree changed"));
        }
        let listing = self.git(
            &repository,
            &[
                "ls-tree".to_string(),
                "-r".to_string(),
                "-z".to_string(),
                "--full-tree".to_string(),
                candidate.to_string(),
            ],
        )?;
        let mut files: BTreeMap<String, Value> = BTreeMap::new();
        for row in listing.split(|byte| *byte == 0) {
            if row.is_empty() {
                continue;
            }
            let row = String::from_utf8_lossy(row).into_owned();
            let Some((descriptor, path)) = row.split_once('\t') else {
                return Err(store("Unsupported failed candidate proof"));
            };
            let fields: Vec<&str> = descriptor.split(' ').collect();
            if fields.len() != 3
                || fields[1] != "blob"
                || !matches!(fields[0], "100644" | "100755")
                || files.len() >= 20000
            {
                return Err(store("Unsupported failed candidate proof"));
            }
            files.insert(path.to_string(), json!([fields[0], fields[2]]));
        }
        let mut old_files: BTreeMap<String, Value> = BTreeMap::new();
        let mut new_files: BTreeMap<String, Value> = BTreeMap::new();
        for (path, entry) in &files {
            if old_helper.policy.profile_protects(path, EVENT_PROFILE)? {
                old_files.insert(path.clone(), entry.clone());
            }
            if new_helper.policy.profile_protects(path, EVENT_PROFILE)? {
                new_files.insert(path.clone(), entry.clone());
            }
        }
        let m38: HashSet<&str> = M38_PATHS.iter().copied().collect();
        let added: HashSet<&str> = new_files
            .keys()
            .map(|key| key.as_str())
            .filter(|key| !old_files.contains_key(*key))
            .collect();
        let removed: HashSet<&str> = old_files
            .keys()
            .map(|key| key.as_str())
            .filter(|key| !new_files.contains_key(*key))
            .collect();
        if added != m38 || !removed.is_empty() {
            return Err(store("Verifier drift is not the exact M38 defect"));
        }
        let branch_scope = text(old, "branch_scope");
        if gate_manifest_for(&new_files, OLD_HELPER, branch_scope)?
            != text(old, "gate_manifest_sha256")
            || gate_manifest_for(&old_files, OLD_HELPER, branch_scope)?
                == text(old, "gate_manifest_sha256")
        {
            return Err(store("Historical gate mismatch was not reproduced"));
        }
        let expected_new = gate_manifest_for(&new_files, &new_sha, branch_scope)?;
        let produced = jenkins_gate_manifest(&selected, &files, old["branch_scope"].as_str(), true)
            .map_err(|error| WorkError::store(error.to_string()))?;
        if produced.2 != expected_new {
            return Err(store(
                "Fixed producer and actual helper policy still differ",
            ));
        }
        let proof = json!({
            "cleanup_confirmed": true,
            "checks_executed": 0,
            "matched_m38_policy": true,
            "old_action_id": action,
            "old_helper_sha256": OLD_HELPER,
            "old_receipt_sha256": digest,
            "index_sha256": sha256_of(&index_raw),
            "binding_sha256": sha256_of(&binding_raw),
            "publication_config_sha256": sha256_of(&pub_raw),
            "delivery_config_sha256": sha256_of(&delivery_raw),
            "root_config_sha256": sha256_of(&root_config_raw),
            "new_helper_sha256": new_sha,
            "new_gate_manifest_sha256": expected_new,
            "launcher_sha256": new_sha,
            "deployed_fix_revision": command.deployed_fix_revision,
            "active_runtime_sha256": sha256_of(&root_read_default(&module)?),
        });
        let module = guard.close()?;
        let _ = module;
        NativePostfixEvidence::new(
            Uuid::parse_str(text(q, "review_id")).map_err(|e| store(&e.to_string()))?,
            text(q, "candidate_commit").to_string(),
            digest,
            command.deployed_fix_revision.clone(),
            new_sha,
            proof,
        )
        .map_err(WorkError::store)
    }
}
