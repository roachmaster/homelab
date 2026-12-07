use std::path::Path;

use serde_json::{json, Map, Value};
use uuid::Uuid;

use crate::publication::ci_contract::{LEGACY_PROFILE, SCOPED_PROFILE};
use crate::publication::ci_phases::EVENT_PROFILE;
use crate::publication::durable_files::{effective_uid, read_private};
use crate::publication::native_identity_provider::NativeVerificationIdentityProvider;
use crate::publication::publication_clients::PublicationError;
use crate::publication::trusted_delivery::{
    digest as validate_digest, gate_ref, native_action_ids, sha as validate_sha, validate_uid,
};

use super::*;

impl NativeJenkinsVerification {
    /// Install the content-identity provider; construction with
    /// the content-v2 protocol and no usable provider is refused,
    /// mirroring the Python constructor's TypeError.
    pub fn install_identities(
        &mut self,
        provider: Option<NativeVerificationIdentityProvider>,
    ) -> Result<(), PublicationError> {
        if self.config.native_identity_protocol == "content-v2" && provider.is_none() {
            return Err(err("Selected content identity provider is unavailable"));
        }
        self.identities = provider;
        Ok(())
    }

    pub(super) fn expected_spool_request(
        &mut self,
        binding: &Value,
        scope: &Map<String, Value>,
        action: &str,
    ) -> Result<Map<String, Value>, PublicationError> {
        let request = &binding["request"];
        let plan = self.plan(binding)?;
        let mut expected = Map::new();
        expected.insert("version".to_string(), json!(plan.result_version()));
        expected.insert("action_id".to_string(), json!(action));
        expected.insert(
            "workflow_id".to_string(),
            json!(text_map(scope, "workflow_id")),
        );
        expected.insert(
            "project_alias".to_string(),
            json!(text_map(scope, "project_alias")),
        );
        expected.insert(
            "candidate_commit".to_string(),
            json!(validate_sha(text(request, "candidate_commit"))
                .map_err(|_| err("native_ci_source_unsupported"))?),
        );
        expected.insert(
            "candidate_tree".to_string(),
            json!(validate_sha(text(request, "candidate_tree"))
                .map_err(|_| err("native_ci_source_unsupported"))?),
        );
        expected.insert(
            "expected_main".to_string(),
            json!(validate_sha(text(request, "integration_base"))
                .map_err(|_| err("native_ci_source_unsupported"))?),
        );
        expected.insert(
            "gate_manifest_sha256".to_string(),
            json!(gate_ref(text(request, "gate_manifest_sha256"))
                .map_err(|_| err("native_ci_source_unsupported"))?),
        );
        expected.insert(
            "verification_profile".to_string(),
            json!(request
                .get("verification_profile")
                .and_then(Value::as_str)
                .unwrap_or(LEGACY_PROFILE)),
        );
        expected.insert(
            "correlation_id".to_string(),
            json!(text_map(scope, "correlation_id")),
        );
        if let Some(branch_scope) = request.get("branch_scope") {
            expected.insert("branch_scope".to_string(), branch_scope.clone());
        }
        Ok(expected)
    }

    pub(super) fn spool_request_matches(
        &mut self,
        binding: &Value,
        scope: &Map<String, Value>,
        action: &str,
    ) -> bool {
        let spool = self.delivery.config.spool_root.join(action);
        if spool
            .symlink_metadata()
            .map(|meta| meta.file_type().is_symlink())
            .unwrap_or(false)
        {
            return false;
        }
        let submitted_path = spool.join("request.json");
        let exists = submitted_path.exists()
            || submitted_path
                .symlink_metadata()
                .map(|meta| meta.file_type().is_symlink())
                .unwrap_or(false);
        if !exists {
            return true;
        }
        let Ok(expected) = self.expected_spool_request(binding, scope, action) else {
            return false;
        };
        let Ok(submitted) = read_json(&submitted_path, Some(effective_uid())) else {
            return false;
        };
        let Some(object) = submitted.as_object() else {
            return false;
        };
        let bundle_key = "bundle_sha256".to_string();
        let mut expected_keys: Vec<&String> = expected.keys().collect();
        expected_keys.push(&bundle_key);
        if object.len() != expected_keys.len()
            || !expected_keys.iter().all(|key| object.contains_key(*key))
            || !is_int(&submitted["version"])
        {
            return false;
        }
        if expected
            .iter()
            .any(|(key, value)| submitted.get(key) != Some(value))
        {
            return false;
        }
        validate_digest(text(&submitted, "bundle_sha256")).is_ok()
    }

    pub(super) fn store_inactive(&mut self, scope: &Map<String, Value>) -> bool {
        let scope_value = Value::Object(scope.clone());
        let Ok(current) = self.store.native_ci_binding(&scope_value) else {
            return false;
        };
        if self.scope(&current, &scope_value).is_err() {
            return false;
        }
        current.get("active") == Some(&json!(false))
            && matches!(
                current.get("state").and_then(Value::as_str),
                Some("completed" | "cancelled" | "superseded" | "inactive")
            )
    }

    /// A retired action may have been cancelled before a POST
    /// ever existed. This recognizes only the trusted producer's
    /// exact never-submitted receipt.
    pub(super) fn historical_no_process(
        &mut self,
        directory: &Path,
        binding: &Value,
        scope: &Map<String, Value>,
    ) -> bool {
        let action = text(&binding["request"], "action_id").to_string();
        let cancelled = directory.join("cancel-observation.json");
        let intent = directory.join("cancel-intent.json");
        if !cancelled.exists() || !intent.exists() {
            return false;
        }
        let Ok(value) = read_json(&cancelled, Some(effective_uid())) else {
            return false;
        };
        let receipt = value.get("receipt").cloned().unwrap_or(Value::Null);
        let receipt_keys_ok = receipt
            .as_object()
            .map(|object| {
                object.len() == 3
                    && object.contains_key("provider")
                    && object.contains_key("target_action_id")
                    && object.contains_key("process_started")
            })
            .unwrap_or(false);
        if value.get("status").and_then(Value::as_str) != Some("cancelled")
            || !receipt_keys_ok
            || receipt.get("provider").and_then(Value::as_str) != Some("jenkins")
            || text(&receipt, "target_action_id") != action
            || receipt.get("process_started") != Some(&json!(false))
        {
            return false;
        }
        let Ok(intent_value) = read_json(&intent, Some(effective_uid())) else {
            return false;
        };
        if intent_value
            != json!({
                "version": binding["version"],
                "action_id": action,
                "scope": Value::Object(scope.clone()),
            })
        {
            return false;
        }
        let journal = directory.join("jenkins.json");
        let result = self
            .delivery
            .config
            .results_root
            .join(format!("{action}.json"));
        let present = |path: &Path| {
            path.exists()
                || path
                    .symlink_metadata()
                    .map(|meta| meta.file_type().is_symlink())
                    .unwrap_or(false)
        };
        if present(&journal) || present(&result) {
            return false;
        }
        let observed = directory.join("observation.json");
        if observed.exists() {
            let Ok(previous) = read_json(&observed, Some(effective_uid())) else {
                return false;
            };
            if previous.get("status").and_then(Value::as_str) != Some("pending") {
                return false;
            }
        }
        if !self.spool_request_matches(binding, scope, &action) {
            return false;
        }
        self.store_inactive(scope)
    }

    /// Read-only cleanup proof for an inactive action's retired
    /// transport. This cannot authorize a replay, CI pass or new
    /// effect.
    pub(super) fn historical_terminal(&mut self, directory: &Path) -> bool {
        self.historical_terminal_inner(directory).unwrap_or(false)
    }

    pub(super) fn historical_terminal_inner(&mut self, directory: &Path) -> Option<bool> {
        let action = validate_uid(directory.file_name()?.to_str()?).ok()?;
        let binding = read_json(
            &directory.join("native-binding.json"),
            Some(effective_uid()),
        )
        .ok()?;
        let profile = binding["request"]
            .get("verification_profile")
            .and_then(Value::as_str)
            .unwrap_or(LEGACY_PROFILE)
            .to_string();
        if !matches!(
            profile.as_str(),
            LEGACY_PROFILE
                | SCOPED_PROFILE
                | EVENT_PROFILE
                | forge_ci_common::native_policy::NATIVE_PROFILE
        ) {
            return Some(false);
        }
        let frozen_version = binding_version(&profile).ok()?;
        let transport = self.transport_digest().ok()?;
        let stored_transport = text(&binding, "transport_sha256");
        if binding.get("version").and_then(Value::as_str) != Some(frozen_version.as_str())
            || stored_transport == transport
            || validate_digest(stored_transport).ok()? != stored_transport
        {
            return Some(false);
        }
        let request = binding["request"].clone();
        let scope = self.scope(&binding["scope"], &request).ok()?;
        if text(&request, "action_id") != action
            || IDENTITY
                .iter()
                .any(|key| request.get(*key) != scope.get(*key))
        {
            return Some(false);
        }
        let mut identity = Value::Object(scope.clone());
        identity["candidate_commit"] =
            json!(validate_sha(text(&request, "candidate_commit")).ok()?);
        identity["candidate_tree"] = json!(validate_sha(text(&request, "candidate_tree")).ok()?);
        identity["native_gate_manifest_sha256"] =
            json!(validate_digest(text(&binding, "native_gate_manifest_sha256")).ok()?);
        let ids = native_action_ids(&frozen_version, &identity).ok()?;
        let prepare = Uuid::parse_str(&action)
            .map(|uuid| Uuid::new_v5(&uuid, b"candidate-bundle").to_string())
            .unwrap_or_default();
        if !ids.iter().any(|candidate| candidate == &action)
            || text(&request, "prepare_action_id") != prepare
        {
            return Some(false);
        }
        if self.historical_no_process(directory, &binding, &scope) {
            return Some(true);
        }
        let mut observed: Option<Value> = None;
        for (filename, terminal) in [
            ("observation.json", ["passed", "failed"].as_slice()),
            ("cancel-observation.json", ["cancelled"].as_slice()),
        ] {
            let path = directory.join(filename);
            if path.exists() {
                let value = read_json(&path, Some(effective_uid())).ok()?;
                if terminal.contains(
                    &value
                        .get("status")
                        .and_then(Value::as_str)
                        .unwrap_or_default(),
                ) && value["receipt"].get("cleanup_confirmed") == Some(&json!(true))
                {
                    observed = Some(value);
                    break;
                }
            }
        }
        let observed = observed?;
        let receipt = observed["receipt"].clone();
        if observed.get("status").and_then(Value::as_str) == Some("cancelled")
            && text(&receipt, "target_action_id") != action
        {
            return Some(false);
        }
        let raw_request = read_private(
            &self
                .delivery
                .config
                .spool_root
                .join(&action)
                .join("request.json"),
            65_536,
            Some(effective_uid()),
        )
        .ok()?;
        let submitted: Value = serde_json::from_slice(&raw_request).ok()?;
        let plan = self.plan(&binding).ok()?;
        let expected = self
            .expected_spool_request(&binding, &scope, &action)
            .ok()?;
        let submitted_object = submitted.as_object()?;
        if submitted_object.len() != expected.len() + 1
            || !submitted_object.contains_key("bundle_sha256")
            || !expected
                .keys()
                .all(|key| submitted_object.contains_key(key))
            || !is_int(&submitted["version"])
            || expected
                .iter()
                .any(|(key, value)| submitted.get(key) != Some(value))
        {
            return Some(false);
        }
        validate_digest(text(&submitted, "bundle_sha256")).ok()?;
        let root_raw = read_private(
            &self
                .delivery
                .config
                .results_root
                .join(format!("{action}.json")),
            262_144,
            Some(0),
        )
        .ok()?;
        let root: Value = serde_json::from_slice(&root_raw).ok()?;
        if validate_digest(text(&receipt, "check_receipt_sha256")).ok()? != sha256_hex(&root_raw)
            || !is_int(&root["version"])
            || root["version"].as_i64() != Some(plan.result_version())
            || (plan.coverage().is_some() && root.get("coverage") != plan.coverage().as_ref())
            || !matches!(
                root.get("status").and_then(Value::as_str),
                Some("passed" | "failed")
            )
            || root.get("cleanup_confirmed") != Some(&json!(true))
            || expected
                .iter()
                .filter(|(key, _)| key.as_str() != "project_alias")
                .any(|(key, value)| root.get(key) != Some(value))
            || text(&root, "request_sha256") != sha256_hex(&raw_request)
        {
            return Some(false);
        }
        if plan.profile == forge_ci_common::native_policy::NATIVE_PROFILE
            && plan.scope == "branch"
            && observed["status"] == "passed"
            && (!plan.accepts_branch_pass(&root)
                || root["workspace_line_coverage"] != receipt["workspace_line_coverage"])
        {
            return Some(false);
        }
        validate_digest(text(&root, "log_sha256")).ok()?;
        if (observed.get("status").and_then(Value::as_str) != Some("cancelled")
            || receipt.get("log_sha256").is_some())
            && receipt.get("log_sha256") != root.get("log_sha256")
        {
            return Some(false);
        }
        if root.get("branch_scope").is_some() != request.get("branch_scope").is_some() {
            return Some(false);
        }
        if observed.get("status").and_then(Value::as_str) == Some("passed")
            && root.get("status").and_then(Value::as_str) != Some("passed")
        {
            return Some(false);
        }
        let checks = root.get("checks").and_then(Value::as_array)?;
        let commands = plan.checks.clone();
        let checks_valid = checks.len() <= commands.len()
            && checks.iter().enumerate().all(|(index, check)| {
                let Some(object) = check.as_object() else {
                    return false;
                };
                object.len() == 3
                    && is_int(&check["index"])
                    && check["index"].as_i64() == Some(index as i64)
                    && check["argv"] == json!(commands[index])
                    && is_int(&check["returncode"])
            });
        if !checks_valid {
            return Some(false);
        }
        if root.get("status").and_then(Value::as_str) == Some("passed")
            && (checks.len() != commands.len()
                || checks
                    .iter()
                    .any(|check| check["returncode"].as_i64() != Some(0)))
        {
            return Some(false);
        }
        Some(self.store_inactive(&scope))
    }
}
