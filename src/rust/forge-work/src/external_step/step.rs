use serde_json::{json, Value};

use crate::branch_scope::{derive_branch_scope, validate_branch_name, validate_branch_scope};
use crate::execution_policy::sha256_canonical;
use crate::external_identity::validate_content_identity;
use crate::external_review::ExternalSourceIntegration;
use crate::external_tx::ExternalTx;
use crate::external_workflow::{is_hex, ExternalWorkflowStore};
use crate::strict_json::parse_strict;
use crate::validation::is_int;
use crate::work_error::WorkError;
use crate::workflow::{coordinator_actor, int_of, text, uuid_of};

use super::*;

impl ExternalWorkflowStore {
    /// _validate_prepared_branch_scope.
    pub(super) fn validate_prepared_branch_scope(candidate: &Value) -> Result<String, String> {
        let scope_raw = candidate["branch_scope"]
            .as_str()
            .ok_or_else(|| "Invalid workflow branch scope".to_string())?;
        let scope = validate_branch_scope(
            scope_raw,
            text(candidate, "candidate_commit"),
            text(candidate, "integration_base"),
        )?;
        let source_branch = candidate["source_branch"].as_str();
        if scope == "detached" {
            if !candidate["source_branch"].is_null() {
                return Err("Detached candidate must not carry source_branch".to_string());
            }
        } else if scope == "main" {
            if candidate["candidate_commit"] != candidate["integration_base"] {
                return Err("Non-main candidate cannot claim main branch scope".to_string());
            }
            if !matches!(source_branch, None | Some("main")) {
                return Err("Main branch scope conflicts with source_branch".to_string());
            }
        } else if let Some(branch) = source_branch {
            let expected = derive_branch_scope(
                text(candidate, "candidate_commit"),
                text(candidate, "integration_base"),
                Some(branch),
            )?;
            if expected != scope {
                return Err("Candidate branch_scope conflicts with source_branch".to_string());
            }
        }
        Ok(scope)
    }

    /// _candidate_manifest: the strict version-1 author
    /// manifest.
    pub(super) fn candidate_manifest(content: &str) -> Result<Value, String> {
        let value = parse_strict(content).map_err(|_| "Invalid candidate manifest".to_string())?;
        let object = value
            .as_object()
            .ok_or_else(|| "Invalid candidate manifest".to_string())?;
        let required = [
            "version",
            "candidate_commit",
            "candidate_tree",
            "base_revision",
            "summary",
        ];
        let keys_ok = required.iter().all(|key| object.contains_key(*key))
            && object
                .keys()
                .all(|key| required.contains(&key.as_str()) || key == "source_branch");
        if !keys_ok || !is_int(&object["version"]) || object["version"].as_i64() != Some(1) {
            return Err("Invalid candidate manifest".to_string());
        }
        for key in ["candidate_commit", "candidate_tree", "base_revision"] {
            if !is_hex(&object[key], 40) {
                return Err("Invalid candidate source identity".to_string());
            }
        }
        let summary = object["summary"]
            .as_str()
            .ok_or_else(|| "Invalid candidate source identity".to_string())?;
        if summary.len() > 4096 {
            return Err("Invalid candidate source identity".to_string());
        }
        if !object["source_branch"].is_null() {
            let branch = object["source_branch"]
                .as_str()
                .ok_or_else(|| "Invalid Git branch name".to_string())?;
            validate_branch_name(branch)?;
            if branch == "main" && object["candidate_commit"] != object["base_revision"] {
                return Err("Non-main candidate cannot claim main source branch".to_string());
            }
        }
        Ok(value)
    }

    /// _step: one phase-machine advance for a leased
    /// workflow.
    #[allow(clippy::too_many_lines)]
    pub(crate) fn step(&self, tx: &mut dyn ExternalTx, w: &mut Value) -> Result<bool, WorkError> {
        let root = self.task(tx, w, Some(uuid_of(w, "root_task_id")))?;
        let task = if uuid_of(w, "active_task_id") == uuid_of(w, "root_task_id") {
            root.clone()
        } else {
            self.task(tx, w, None)?
        };
        let cancelled =
            |row: &Value| matches!(text(row, "status"), "cancelled" | "cancel_requested");
        if text(w, "phase") != "merging" && (cancelled(&root) || cancelled(&task)) {
            let note = if cancelled(&root) {
                "Root workflow task cancellation observed."
            } else {
                "Author task cancellation observed."
            };
            return self.cancel_locked(tx, w, note, &coordinator_actor(), "workflow_cancelled");
        }
        if matches!(
            text(w, "phase"),
            "plan" | "plan_revision" | "implement" | "repair"
        ) {
            let Some(artifact) = self.artifact(tx, w, &task)? else {
                if matches!(
                    text(&task, "status"),
                    "failed"
                        | "blocked_auth"
                        | "blocked_permission"
                        | "quota_blocked"
                        | "needs_reconcile"
                ) {
                    self.escalate(
                        tx,
                        w,
                        &format!("External author cannot continue: {}", text(&task, "status")),
                        true,
                        None,
                    )?;
                    return Ok(true);
                }
                return Ok(false);
            };
            if !self.source(tx, w, &artifact, &task)? {
                return Ok(false);
            }
            if !w["state"]["pending_rebase"].is_null() {
                let summary = state_pop(w, "pending_rebase");
                let cause = state_pop(w, "pending_rebase_cause");
                return self.revise(
                    tx,
                    w,
                    "code",
                    &json!({"summary": summary, "findings": []}),
                    &artifact,
                    ReviseOptions {
                        retry_kind: Some("merge".to_string()),
                        source_id: cause["source_id"].as_str().map(str::to_string),
                        evidence_digest: cause["digest"].as_str().map(str::to_string),
                        ..Default::default()
                    },
                );
            }
            if text(&task, "mode") == "plan" {
                let retry = if !w["state"]["operator_rescue_pending"].is_null()
                    && w["state"]["operator_rescue_pending"].as_bool() == Some(true)
                {
                    int_of(&w["state"], "review_retries")
                } else {
                    0
                };
                state_pop(w, "operator_rescue_pending");
                self.queue_review(tx, w, &task, &artifact, "plan", retry, None)?;
                return Ok(true);
            }
            let manifest = match Self::candidate_manifest(text(&artifact, "content")) {
                Ok(manifest) => manifest,
                Err(_) => {
                    return self.revise(
                        tx,
                        w,
                        "code",
                        &json!({
                            "summary": "Return the exact candidate JSON manifest with version,candidate_commit,candidate_tree,base_revision,summary (and optional source_branch). Preserve your existing branch and completed work.",
                            "findings": [],
                        }),
                        &artifact,
                        ReviseOptions {
                            retry_kind: Some("feedback_delivery".to_string()),
                            source_id: Some(format!(
                                "artifact:{}",
                                text(&artifact, "assignment_id")
                            )),
                            evidence_digest: Some(
                                text(&artifact, "sha256").to_string(),
                            ),
                            ..Default::default()
                        },
                    );
                }
            };
            if manifest["base_revision"] != task["base_revision"] {
                let returned = json!({
                    "candidate_commit": manifest["candidate_commit"],
                    "candidate_tree": manifest["candidate_tree"],
                    "base_revision": manifest["base_revision"],
                });
                let history = if w["state"]["manifest_returns"].is_object() {
                    w["state"]["manifest_returns"].clone()
                } else {
                    json!({"rounds": 0, "last": null})
                };
                let recorded = if w["state"]["candidate"].is_object() {
                    w["state"]["candidate"].clone()
                } else {
                    json!({})
                };
                let recorded_commit = if recorded
                    .as_object()
                    .map(|object| object.contains_key("author_candidate_commit"))
                    .unwrap_or(false)
                {
                    recorded["author_candidate_commit"].clone()
                } else {
                    recorded["candidate_commit"].clone()
                };
                let repeated = history["last"] == returned
                    || (recorded_commit == manifest["candidate_commit"]
                        && recorded["integration_base"] == manifest["base_revision"]);
                let rounds = int_of(&history, "rounds");
                if repeated || rounds >= crate::external_workflow::MANIFEST_RETURN_LIMIT {
                    w["state"]["manifest_returns"] = json!({
                        "rounds": rounds,
                        "last": returned,
                        "stopped": true,
                    });
                    let lead = if repeated {
                        format!(
                            "The author returned the identical candidate manifest at base {}",
                            text(&manifest, "base_revision")
                        )
                    } else {
                        format!(
                            "The bounded manifest-return budget is exhausted at base {}",
                            text(&manifest, "base_revision")
                        )
                    };
                    self.escalate(
                        tx,
                        w,
                        &format!(
                            "{lead} although base {} was requested. Manifest-return loop stopped; the candidate and all tasks are retained.",
                            text(&task, "base_revision")
                        ),
                        false,
                        None,
                    )?;
                    return Ok(true);
                }
                w["state"]["manifest_returns"] = json!({
                    "rounds": rounds + 1,
                    "last": returned,
                });
                return self.revise(
                    tx,
                    w,
                    "code",
                    &json!({
                        "summary": format!(
                            "Return the exact candidate manifest at the originally supplied base {}. Preserve the existing implementation.",
                            text(&task, "base_revision")
                        ),
                        "findings": [],
                    }),
                    &artifact,
                    ReviseOptions {
                        retry_kind: Some("feedback_delivery".to_string()),
                        source_id: Some(format!(
                            "artifact:{}",
                            text(&artifact, "assignment_id")
                        )),
                        evidence_digest: Some(text(&artifact, "sha256").to_string()),
                        ..Default::default()
                    },
                );
            }
            let mut request = json!({
                "source_task_id": uuid_of(&task, "id").to_string(),
                "source_assignment_id": artifact["assignment_id"],
                "source_sha256": artifact["sha256"],
                "base_revision": manifest["base_revision"],
                "candidate_commit": manifest["candidate_commit"],
                "candidate_tree": manifest["candidate_tree"],
            });
            let identity_protocol = w["state"]["identity_protocol"]
                .as_str()
                .unwrap_or("legacy-v1")
                .to_string();
            if !matches!(identity_protocol.as_str(), "legacy-v1" | "content-v2") {
                return Err(WorkError::store("Invalid frozen identity protocol"));
            }
            if identity_protocol == "content-v2" {
                request["identity_protocol"] = json!("content-v2");
            }
            request["agent_profile"] = w["author_profile"].clone();
            request["root_task_id"] = json!(uuid_of(w, "root_task_id").to_string());
            if let Some(branch) = self
                .profiles
                .get(text(w, "author_profile"))
                .and_then(|profile| profile.branch.clone())
            {
                request["expected_agent_branch"] = json!(branch);
            }
            if !manifest["source_branch"].is_null() {
                request["source_branch"] = manifest["source_branch"].clone();
            }
            let mut prepare_key = text(&artifact, "sha256").to_string();
            if w["state"]["operator_rescue_pending"].as_bool() == Some(true) {
                if let Some(epoch) = w["state"]["operator_source_epoch"].as_str() {
                    prepare_key += &format!(":{epoch}");
                }
            }
            if let Some(epoch) = w["state"]["prepare_refresh_epoch"].as_str() {
                prepare_key += &format!(":{epoch}");
            }
            let a = self.action(tx, w, "prepare", &prepare_key, &request)?;
            if text(&a, "status") == "failed" {
                if text(&a["result"], "status") == "main_changed" {
                    if text(&a["result"]["receipt"], "reason") == "source_conflict" {
                        return self.request_rebase(
                            tx,
                            w,
                            "Trusted preparation found an actual source conflict. Rebase the preserved implementation onto the new trusted base and return its exact manifest.",
                            Some(&a),
                        );
                    }
                    return self.request_integration_refresh(tx, w, &a);
                }
                return self.revise(
                    tx,
                    w,
                    "code",
                    &json!({
                        "summary": a["result"]["summary"],
                        "findings": [],
                    }),
                    &artifact,
                    ReviseOptions {
                        retry_kind: Some("verification".to_string()),
                        source_id: Some(format!("delivery:{}", uuid_of(&a, "action_id"))),
                        evidence_digest: Some(sha256_canonical(&a["result"])),
                        ..Default::default()
                    },
                );
            }
            if text(&a, "status") != "completed" {
                return Ok(false);
            }
            let candidate = a["result"]["receipt"].clone();
            for key in ["candidate_commit", "candidate_tree", "integration_base"] {
                if !is_hex(&candidate[key], 40) {
                    return Err(WorkError::store("Unverified delivery candidate"));
                }
            }
            if candidate
                .as_object()
                .map(|object| object.contains_key("source_integration"))
                .unwrap_or(false)
            {
                let integration =
                    ExternalSourceIntegration::from_value(&candidate["source_integration"])
                        .map_err(WorkError::store)?;
                let action_id = uuid_of(&a, "action_id").to_string();
                if integration.prepare_action_id != action_id
                    || py_str(&candidate["prepare_action_id"]) != action_id
                    || integration.source_base_revision != text(&manifest, "base_revision")
                    || integration.source_candidate_commit != text(&manifest, "candidate_commit")
                    || integration.source_candidate_tree != text(&manifest, "candidate_tree")
                    || py_str(&candidate["author_candidate_commit"])
                        != text(&manifest, "candidate_commit")
                    || integration.integration_base != text(&candidate, "integration_base")
                    || integration.candidate_tree != text(&candidate, "candidate_tree")
                    || integration.integration_base == integration.source_base_revision
                {
                    return Err(WorkError::store(
                        "Prepared integration differs from its immutable author source",
                    ));
                }
            } else if candidate["candidate_tree"] != manifest["candidate_tree"]
                || candidate["integration_base"] != manifest["base_revision"]
            {
                return Err(WorkError::store(
                    "Prepared source differs from author candidate or trusted base",
                ));
            }
            for key in ["diff_sha256", "gate_source_sha256"] {
                if !is_hex(&candidate[key], 64) {
                    return Err(WorkError::store("Candidate lacks exact gate/diff digests"));
                }
            }
            let gate = validate_gate_reference(&candidate["gate_manifest_sha256"])?;
            if gate.contains(':')
                && gate
                    != format!(
                        "{}:{}",
                        py_str(&candidate["verification_profile"]),
                        py_str(&candidate["branch_scope"])
                    )
            {
                return Err(WorkError::store(
                    "Prepared gate contract differs from its verification profile or branch scope",
                ));
            }
            if identity_protocol == "content-v2" {
                if candidate["identity_protocol"].as_str() != Some("content-v2") {
                    return Err(WorkError::store(
                        "Prepared candidate lost its content protocol",
                    ));
                }
                let content = validate_content_identity(&candidate["content_identity"])
                    .map_err(WorkError::store)?;
                let action_id = uuid_of(&a, "action_id").to_string();
                if content["verification"]["generation"].as_str() != Some(action_id.as_str())
                    || py_str(&candidate["prepare_action_id"]) != action_id
                {
                    return Err(WorkError::store(
                        "Content identity is bound to a different preparation generation",
                    ));
                }
            } else if candidate
                .as_object()
                .map(|object| object.contains_key("content_identity"))
                .unwrap_or(false)
            {
                return Err(WorkError::store(
                    "Legacy generation cannot change identity protocol",
                ));
            }
            Self::validate_prepared_branch_scope(&candidate).map_err(WorkError::store)?;
            let changes = &candidate["protected_gate_changes"];
            let changes_ok = changes
                .as_array()
                .map(|list| {
                    list.len() <= 256
                        && list.iter().all(|change| {
                            change.is_object() && change["finding_id"].as_str().is_some()
                        })
                })
                .unwrap_or(false);
            if !changes_ok {
                return Err(WorkError::store("Invalid protected gate change manifest"));
            }
            self.resolve_retry(
                tx,
                w,
                "feedback_delivery",
                &format!("artifact:{}", text(&artifact, "assignment_id")),
                text(&artifact, "sha256"),
            )?;
            w["state"]["base_revision"] = candidate["integration_base"].clone();
            w["state"]["candidate_source"] = json!({
                "source_assignment_id": artifact["assignment_id"],
                "source_sha256": artifact["sha256"],
            });
            w["state"]["candidate"] = candidate;
            let retry = if w["state"]["operator_rescue_pending"].as_bool() == Some(true) {
                int_of(&w["state"], "review_retries")
            } else {
                0
            };
            state_pop(w, "operator_rescue_pending");
            self.queue_review(tx, w, &task, &artifact, "code", retry, None)?;
            return Ok(true);
        }
        if matches!(text(w, "phase"), "plan_review" | "code_review") {
            return self.consume_review(tx, w);
        }
        if text(w, "phase") == "checks" {
            return self.consume_verification(tx, w);
        }
        if text(w, "phase") == "merging" {
            return self.consume_merge(tx, w);
        }
        Ok(false)
    }
}
