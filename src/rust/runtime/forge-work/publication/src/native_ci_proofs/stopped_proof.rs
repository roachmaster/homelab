use std::collections::HashSet;
use std::path::{Path, PathBuf};

use crate::native_ci_postfix::ReprepareProofPort;
use crate::WorkError;
use serde_json::{json, Value};
use uuid::Uuid;

use crate::publication::durable_files::read_private;
use crate::publication::trusted_delivery::native_action_ids;

use super::*;

// ---------------------------------------------------------------------------
// NativeCiStoppedProof (reprepare)

/// The reprepare recovery's proof scope.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeCiProofConfig {
    pub state_root: PathBuf,
    pub owner_uid: u32,
}

impl NativeCiProofConfig {
    pub fn new(state_root: PathBuf, owner_uid: u32) -> Result<Self, String> {
        if !state_root.is_absolute()
            || state_root
                .components()
                .any(|part| part == std::path::Component::ParentDir)
        {
            return Err("Invalid trusted CI proof scope".to_string());
        }
        Ok(Self {
            state_root,
            owner_uid,
        })
    }
}

/// Read only the selected publication scope; never stop or
/// submit a process.
pub struct NativeCiStoppedProof {
    config: NativeCiProofConfig,
}

impl NativeCiStoppedProof {
    pub fn new(config: NativeCiProofConfig) -> Self {
        Self { config }
    }
}

impl ReprepareProofPort for NativeCiStoppedProof {
    fn acquire(&self, task: &Value, review: &Value, workflow: &Value) -> Result<Value, WorkError> {
        let root = &self.config.state_root;
        let read = |path: &Path| -> Result<(Value, String), WorkError> {
            let raw = read_private(path, 262144, Some(self.config.owner_uid))
                .map_err(WorkError::store)?;
            let value: Value = serde_json::from_slice(&raw)
                .map_err(|error| WorkError::store(error.to_string()))?;
            Ok((value, sha256_of(&raw)))
        };
        let reconcile = || WorkError::rejected(409, "reconcile_required");
        let (index, index_sha) = read(
            &root
                .join("reviews")
                .join(format!("{}.json", text(review, "review_id"))),
        )?;
        let keys: HashSet<&str> = index
            .as_object()
            .map(|object| object.keys().map(|key| key.as_str()).collect())
            .unwrap_or_default();
        if keys != HashSet::from(["version", "action_id"])
            || !matches!(
                text(&index, "version"),
                "forge-native-jenkins-v2" | NATIVE_VERSION
            )
        {
            return Err(reconcile());
        }
        let action = Uuid::parse_str(text(&index, "action_id"))
            .map_err(|_| reconcile())?
            .to_string();
        let directory = root.join("actions").join(&action);
        let (binding, binding_sha) = read(&directory.join("native-binding.json"))?;
        let (cancel, cancel_sha) = read(&directory.join("cancel-observation.json"))?;
        let expected = json!({
            "owner_id": task["owner_id"],
            "project_alias": task["project_alias"],
            "task_id": text(task, "id"),
            "attempt_id": text(task, "latest_attempt_id"),
            "review_id": text(review, "review_id"),
            "workflow_id": text(workflow, "workflow_id"),
            "correlation_id": text(task, "correlation_id"),
        });
        let request = &binding["request"];
        let receipt = &cancel["receipt"];
        let identity = json!({
            "owner_id": expected["owner_id"],
            "project_alias": expected["project_alias"],
            "task_id": expected["task_id"],
            "attempt_id": expected["attempt_id"],
            "review_id": expected["review_id"],
            "workflow_id": expected["workflow_id"],
            "correlation_id": expected["correlation_id"],
            "candidate_commit": request["candidate_commit"],
            "candidate_tree": request["candidate_tree"],
            "native_gate_manifest_sha256": binding["native_gate_manifest_sha256"],
        });
        let action_ids = native_action_ids(text(&index, "version"), &identity)
            .map_err(|error| WorkError::store(error.to_string()))?;
        let scope_matches = expected
            .as_object()
            .map(|object| object.iter().all(|(key, value)| &request[key] == value))
            .unwrap_or(false);
        if text(&binding, "version") != text(&index, "version")
            || binding["scope"] != expected
            || !scope_matches
            || text(request, "action_id") != action
            || !action_ids.iter().any(|id| id == &action)
            || text(request, "prepare_action_id")
                != Uuid::new_v5(&Uuid::parse_str(&action).unwrap(), b"candidate-bundle").to_string()
            || request["candidate_commit"] != review["candidate_commit"]
            || request["integration_base"] != review["verification"]["integration_base"]
            || text(&cancel, "status") != "cancelled"
            || text(receipt, "provider") != "jenkins"
            || text(receipt, "target_action_id") != action
            || receipt["process_started"].as_bool() != Some(false)
            || directory.join("jenkins.json").exists()
        {
            return Err(reconcile());
        }
        Ok(json!({
            "action_id": action,
            "index_sha256": index_sha,
            "binding_sha256": binding_sha,
            "cancel_sha256": cancel_sha,
            "process_started": false,
        }))
    }
}
