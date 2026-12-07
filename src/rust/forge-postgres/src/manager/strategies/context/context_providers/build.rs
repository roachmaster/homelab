//! Reads protected evidence and verifies build identity before using its output.

use std::path::{Path, PathBuf};

use forge_work::diagnostic::diagnostic_text;
use forge_work::worker::contexts::{BuildContext, ReviewContext};
use forge_work::worker::lease::Lease;
use serde_json::{json, Value};

use crate::candidate_source::read_regular;
use crate::worker::WorkerApi;
use crate::worker_adapter::lease_to_claim;

const MAX_LOG: usize = 64 * 1024 * 1024;

pub(super) fn valid_jenkins_counter(value: &Value) -> bool {
    forge_work::validation::is_int(value) && value.as_i64().is_some_and(|number| number > 0)
}

pub enum BuildFailure {
    Io(std::io::Error),
    Invalid(String),
}

pub struct BuildContextProvider {
    api: WorkerApi,
    publication: PathBuf,
    results: PathBuf,
    expected_root_uid: u32,
}

impl BuildContextProvider {
    pub fn new(api: WorkerApi, state_root: &Path, results_root: &Path) -> Self {
        Self {
            api,
            publication: state_root.join("publication"),
            results: results_root.to_path_buf(),
            expected_root_uid: 0,
        }
    }

    #[cfg(test)]
    pub(crate) fn with_expected_root_uid(mut self, uid: u32) -> Self {
        self.expected_root_uid = uid;
        self
    }

    pub fn acquire(
        &mut self,
        lease: &Lease,
        feedback: &ReviewContext,
    ) -> Result<Option<BuildContext>, BuildFailure> {
        let claim =
            lease_to_claim(lease).map_err(|error| BuildFailure::Invalid(error.to_string()))?;
        let envelope = self
            .api
            .read_native_delivery_context(&claim)
            .map_err(|error| BuildFailure::Invalid(error.to_string()))?;
        let Some(envelope) = envelope else {
            return Ok(None);
        };
        let invalid = |message: &str| BuildFailure::Invalid(message.to_string());
        let envelope_feedback_id = envelope.feedback_id.to_string();
        let envelope_source_task_id = envelope.source_task_id.to_string();
        let envelope_source_attempt_id = envelope.source_attempt_id.to_string();
        if envelope_feedback_id != feedback.feedback_id.as_deref().unwrap_or_default()
            || envelope.feedback_sha256 != feedback.sha256
        {
            return Err(invalid(
                "Build inspection source does not match repair feedback",
            ));
        }
        let parsed: Value = serde_json::from_slice(&feedback.content)
            .map_err(|_| invalid("Build inspection source changed"))?;
        if envelope_source_attempt_id != parsed["parent_attempt_id"].as_str().unwrap_or_default()
            || envelope.candidate_commit != parsed["candidate_commit"].as_str().unwrap_or_default()
            || envelope.gate_manifest_sha256
                != parsed["gate_manifest_sha256"].as_str().unwrap_or_default()
        {
            return Err(invalid("Build inspection source changed"));
        }
        let review = envelope.review_id.to_string();
        let manifest_raw = read_regular(
            &self.publication.join(&review).join("review.json"),
            current_uid(),
            65536,
        )
        .map_err(BuildFailure::Io)?;
        let manifest: Value = serde_json::from_slice(&manifest_raw)
            .map_err(|_| invalid("Build inspection manifest changed"))?;
        let expected = [
            ("review_id", review.as_str()),
            ("task_id", envelope_source_task_id.as_str()),
            ("attempt_id", envelope_source_attempt_id.as_str()),
            ("candidate_commit", envelope.candidate_commit.as_str()),
            (
                "gate_manifest_sha256",
                envelope.gate_manifest_sha256.as_str(),
            ),
        ];
        if expected
            .iter()
            .any(|(key, value)| manifest[*key].as_str() != Some(*value))
            || manifest["delivery_failure"] != envelope.delivery_failure
        {
            return Err(invalid("Build inspection manifest changed"));
        }
        let failure = &envelope.delivery_failure;
        let failure_ok = failure
            .as_object()
            .map(|object| {
                object.len() == 5
                    && [
                        "version",
                        "tested_candidate",
                        "current_main",
                        "build",
                        "conflict_paths",
                    ]
                    .iter()
                    .all(|key| object.contains_key(*key))
                    && forge_work::validation::is_int(&object["version"])
                    && object["version"].as_i64() == Some(1)
            })
            .unwrap_or(false);
        if !failure_ok {
            return Err(invalid("Invalid delivery failure reference"));
        }
        for key in ["tested_candidate", "current_main"] {
            if !forge_work::validation::is_commit(&failure[key]) {
                return Err(invalid("Invalid build source digest"));
            }
        }
        let build = failure["build"]
            .as_object()
            .filter(|object| {
                object.len() == 5
                    && ["provider", "job", "action_id", "queue_id", "build_number"]
                        .iter()
                        .all(|key| object.contains_key(*key))
                    && object["provider"].as_str() == Some("jenkins")
                    && object["job"].as_str() == Some("forge-native-candidate")
                    && valid_jenkins_counter(&object["build_number"])
                    && (object["queue_id"].is_null() || valid_jenkins_counter(&object["queue_id"]))
            })
            .ok_or_else(|| invalid("Invalid Jenkins build reference"))?
            .clone();
        let action = build["action_id"]
            .as_str()
            .filter(|id| crate::candidate_source::is_canonical_uuid_str(id))
            .ok_or_else(|| invalid("Invalid build identity"))?
            .to_string();
        let action_root = self.publication.join("native-ci/actions").join(&action);
        let binding: Value = serde_json::from_slice(
            &read_regular(
                &action_root.join("native-binding.json"),
                current_uid(),
                65536,
            )
            .map_err(BuildFailure::Io)?,
        )
        .map_err(|_| invalid("Jenkins observation is not this build"))?;
        let observation: Value = serde_json::from_slice(
            &read_regular(&action_root.join("observation.json"), current_uid(), 65536)
                .map_err(BuildFailure::Io)?,
        )
        .map_err(|_| invalid("Jenkins observation is not this build"))?;
        let receipt = &observation["receipt"];
        let request = &binding["request"];
        let scope = binding.get("scope").unwrap_or(request);
        if scope["task_id"].as_str() != Some(envelope_source_task_id.as_str())
            || scope["attempt_id"].as_str() != Some(envelope_source_attempt_id.as_str())
            || scope["project_alias"].as_str() != Some(lease.project_alias.as_str())
            || request["action_id"].as_str() != Some(action.as_str())
            || request["workflow_id"].as_str() != lease.workflow_id.as_deref()
            || request["candidate_commit"] != failure["tested_candidate"]
            || receipt["action_id"].as_str() != Some(action.as_str())
            || receipt["job"] != build["job"]
            || receipt["build_number"] != build["build_number"]
            || receipt["queue_id"] != build["queue_id"]
        {
            return Err(invalid("Jenkins observation is not this build"));
        }
        let raw = read_regular(
            &self.results.join(format!("{action}.json")),
            self.expected_root_uid,
            65536,
        )
        .map_err(BuildFailure::Io)?;
        if forge_work::canonical::sha256_hex(&raw)
            != receipt["check_receipt_sha256"].as_str().unwrap_or_default()
        {
            return Err(invalid("Trusted build receipt changed"));
        }
        let result: Value =
            serde_json::from_slice(&raw).map_err(|_| invalid("Trusted build receipt changed"))?;
        for key in [
            "action_id",
            "workflow_id",
            "candidate_commit",
            "candidate_tree",
            "gate_manifest_sha256",
            "correlation_id",
        ] {
            if result[key] != request[key] {
                return Err(invalid("Trusted build receipt source mismatch"));
            }
        }
        if result["expected_main"] != request["integration_base"] {
            return Err(invalid("Trusted build base mismatch"));
        }
        let log = read_regular(
            &self.results.join(format!("{action}.log")),
            self.expected_root_uid,
            MAX_LOG,
        )
        .map_err(BuildFailure::Io)?;
        if forge_work::canonical::sha256_hex(&log)
            != result["log_sha256"].as_str().unwrap_or_default()
            || result["log_sha256"] != receipt["log_sha256"]
        {
            return Err(invalid("Trusted build log changed"));
        }
        let log_text = String::from_utf8_lossy(&log).into_owned();
        let safe_log = diagnostic_text(&log_text, MAX_LOG);
        let metadata = json!({
            "version": 1,
            "feedback_id": feedback.feedback_id,
            "feedback_sha256": feedback.sha256,
            "workflow_id": lease.workflow_id,
            "task_id": lease.task_id,
            "source_review_id": review,
            "source_task_id": envelope_source_task_id,
            "source_attempt_id": envelope_source_attempt_id,
            "build": build,
            "tested_candidate": result["candidate_commit"],
            "tested_tree": result["candidate_tree"],
            "expected_main_at_build": result["expected_main"],
            "current_main": failure["current_main"],
            "conflict_paths": failure["conflict_paths"],
            "gate_manifest_sha256": result["gate_manifest_sha256"],
            "build_status": result["status"],
            "root_receipt_sha256": forge_work::canonical::sha256_hex(&raw),
            "trusted_log_sha256": result["log_sha256"],
            "sanitized_log_sha256": forge_work::canonical::sha256_hex(safe_log.as_bytes()),
            "log_bytes": safe_log.len(),
        });
        let context = BuildContext {
            metadata: forge_work::canonical::canonical_json(&metadata).into_bytes(),
            log: safe_log.into_bytes(),
            feedback_id: feedback.feedback_id.clone().unwrap_or_default(),
            feedback_sha256: feedback.sha256.clone(),
        };
        context
            .validate(
                feedback.feedback_id.as_deref(),
                Some(feedback.sha256.as_str()),
            )
            .map_err(|message| invalid(&message))?;
        Ok(Some(context))
    }
}

fn current_uid() -> u32 {
    nix::unistd::geteuid().into()
}
