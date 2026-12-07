use std::collections::HashSet;
use std::path::{Path, PathBuf};

use crate::native_ci_completion::{NativePostfixPassEvidence, PostfixPassProofPort};
use crate::WorkError;
use forge_core::io_client::IoClient;
use forge_core::provider::{InstanceProvider, Singleton};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::publication::ci_contract::CiGateContractFactory;
use crate::publication::ci_phases::EVENT_PROFILE;
use crate::publication::durable_files::read_private;
use crate::publication::trusted_delivery::native_action_ids;
use crate::publication::verification::{check_id, protected_retry_observation};

use super::*;

// ---------------------------------------------------------------------------
// NativePostfixPassProof

/// The post-fix pass proof scope.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativePostfixPassConfig {
    pub state_root: PathBuf,
    pub spool_root: PathBuf,
    pub results_root: PathBuf,
    pub worker_uid: u32,
}

impl NativePostfixPassConfig {
    pub fn new(
        state_root: PathBuf,
        spool_root: PathBuf,
        results_root: PathBuf,
        worker_uid: u32,
    ) -> Result<Self, String> {
        let config = Self {
            state_root,
            spool_root,
            results_root,
            worker_uid,
        };
        config.validate()?;
        Ok(config)
    }

    pub(crate) fn validate(&self) -> Result<(), String> {
        let valid = |path: &Path| {
            path.is_absolute()
                && !path
                    .components()
                    .any(|part| part == std::path::Component::ParentDir)
        };
        if !valid(&self.state_root) || !valid(&self.spool_root) || !valid(&self.results_root) {
            return Err("Invalid private post-fix pass proof scope".to_string());
        }
        Ok(())
    }
}

pub(super) fn is_int(value: &Value) -> bool {
    value.as_i64().is_some() && !value.is_boolean()
}

pub(super) fn is_hex(value: &str, length: usize) -> bool {
    value.len() == length
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// Reads needed to verify a saved native CI pass.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PassProofRead {
    /// Bounded result written by the root CI verifier into its configured results directory.
    VerificationResult {
        path: PathBuf,
    },
    /// Bounded console output written by the same protected verifier.
    VerificationLog {
        path: PathBuf,
    },
    WorkerOwned {
        path: PathBuf,
        owner_uid: u32,
    },
    RootOwned {
        path: PathBuf,
        maximum_bytes: usize,
    },
}

/// Filesystem client for the trusted proof store. Ownership, path safety,
/// permissions and size are checked by the protected read helpers.
#[derive(Debug, Clone, Copy, Default)]
pub struct ProtectedPassProofFiles;

impl IoClient for ProtectedPassProofFiles {
    type Request = PassProofRead;
    type Response = Vec<u8>;
    type Error = WorkError;

    fn execute(&self, request: PassProofRead) -> Result<Vec<u8>, WorkError> {
        match request {
            PassProofRead::VerificationResult { path } => {
                read_private(&path, 262144, Some(0)).map_err(WorkError::store)
            }
            PassProofRead::VerificationLog { path } => {
                read_private(&path, 64 * 1024 * 1024, Some(0)).map_err(WorkError::store)
            }
            PassProofRead::WorkerOwned { path, owner_uid } => {
                read_private(&path, 262144, Some(owner_uid)).map_err(WorkError::store)
            }
            PassProofRead::RootOwned {
                path,
                maximum_bytes,
            } => root_read(&path, maximum_bytes),
        }
    }
}

/// Verifies saved CI evidence for the completion resolver.
pub struct NativePostfixPassProof<C = ProtectedPassProofFiles> {
    config: NativePostfixPassConfig,
    file_provider: Singleton<C>,
}

impl<C> NativePostfixPassProof<C> {
    pub(crate) fn new(config: NativePostfixPassConfig, file_provider: Singleton<C>) -> Self {
        Self {
            config,
            file_provider,
        }
    }
}

impl<C> PostfixPassProofPort for NativePostfixPassProof<C>
where
    C: IoClient<Request = PassProofRead, Response = Vec<u8>, Error = WorkError>,
{
    fn acquire(
        &self,
        review: &Value,
        task: &Value,
        workflow: &Value,
        expected_helper_sha: &str,
    ) -> Result<NativePostfixPassEvidence, WorkError> {
        let c = &self.config;
        // Python validates the scope binding first.
        if review["owner_id"] != task["owner_id"]
            || review["project_alias"] != task["project_alias"]
            || review["owner_id"] != workflow["owner_id"]
            || review["project_alias"] != workflow["project_alias"]
            || review["task_id"] != task["id"]
            || task["workflow_id"] != workflow["workflow_id"]
            || text(review, "phase") != "local"
            || !present(review, "finish_token")
        {
            return Err(store("Historical CI source scope changed"));
        }
        let candidate = text(review, "candidate_commit");
        if !is_hex(candidate, 40)
            || !is_hex(text(review, "gate_manifest_sha256"), 64)
            || !is_hex(expected_helper_sha, 64)
        {
            return Err(store("Historical CI source scope changed"));
        }
        let Ok(files) = self.file_provider.acquire();
        let local = |path: &Path| -> Result<Vec<u8>, WorkError> {
            files.execute(PassProofRead::WorkerOwned {
                path: path.to_path_buf(),
                owner_uid: c.worker_uid,
            })
        };
        let index_raw = local(
            &c.state_root
                .join("native-ci/reviews")
                .join(format!("{}.json", text(review, "review_id"))),
        )?;
        let index = strict(&index_raw)?;
        let index_keys: HashSet<&str> = index
            .as_object()
            .map(|object| object.keys().map(|key| key.as_str()).collect())
            .unwrap_or_default();
        if index_keys != HashSet::from(["version", "action_id"])
            || text(&index, "version") != NATIVE_VERSION
        {
            return Err(store("Passed CI index changed"));
        }
        let action = Uuid::parse_str(text(&index, "action_id"))
            .map_err(|_| store("Passed CI index changed"))?
            .to_string();
        let directory = c.state_root.join("native-ci/actions").join(&action);
        let binding_raw = local(&directory.join("native-binding.json"))?;
        let binding = strict(&binding_raw)?;
        let request = &binding["request"];
        let scope = json!({
            "owner_id": task["owner_id"],
            "project_alias": task["project_alias"],
            "task_id": task["id"],
            "attempt_id": review["attempt_id"],
            "review_id": review["review_id"],
            "workflow_id": workflow["workflow_id"],
            "correlation_id": task["correlation_id"],
        });
        let identity = json!({
            "owner_id": scope["owner_id"],
            "project_alias": scope["project_alias"],
            "task_id": scope["task_id"],
            "attempt_id": scope["attempt_id"],
            "review_id": scope["review_id"],
            "workflow_id": scope["workflow_id"],
            "correlation_id": scope["correlation_id"],
            "candidate_commit": request["candidate_commit"],
            "candidate_tree": request["candidate_tree"],
            "native_gate_manifest_sha256": review["gate_manifest_sha256"],
        });
        let action_ids = native_action_ids(NATIVE_VERSION, &identity)
            .map_err(|error| WorkError::store(error.to_string()))?;
        let scope_matches = scope
            .as_object()
            .map(|object| object.iter().all(|(key, value)| &request[key] == value))
            .unwrap_or(false);
        if text(&binding, "version") != NATIVE_VERSION
            || binding["scope"] != scope
            || !scope_matches
            || text(request, "action_id") != action
            || !action_ids.iter().any(|id| id == &action)
            || text(request, "prepare_action_id")
                != Uuid::new_v5(&Uuid::parse_str(&action).unwrap(), b"candidate-bundle").to_string()
            || text(request, "candidate_commit") != candidate
            || text(request, "verification_profile") != EVENT_PROFILE
            || binding["native_gate_manifest_sha256"] != review["gate_manifest_sha256"]
            || text(&binding, "verifier_sha256") != expected_helper_sha
        {
            return Err(store("Passed CI source binding changed"));
        }
        let helper_path = Path::new("/opt/forge-ci")
            .join(format!("native-verifier-{}", &expected_helper_sha[..16]))
            .join("verify-candidate.py");
        let helper_raw = files.execute(PassProofRead::RootOwned {
            path: helper_path,
            maximum_bytes: 2 * 1024 * 1024,
        })?;
        if sha256_of(&helper_raw) != expected_helper_sha {
            return Err(store("Selected post-fix helper changed"));
        }
        let plan = CiGateContractFactory::new(EVENT_PROFILE)
            .map_err(WorkError::store)?
            .create()
            .plan(text(request, "branch_scope"))
            .map_err(WorkError::store)?;
        let expected = json!({
            "version": plan.result_version(),
            "action_id": action,
            "workflow_id": text(workflow, "workflow_id"),
            "project_alias": text(task, "project_alias"),
            "candidate_commit": candidate,
            "candidate_tree": request["candidate_tree"],
            "expected_main": request["integration_base"],
            "branch_scope": request["branch_scope"],
            "gate_manifest_sha256": request["gate_manifest_sha256"],
            "verification_profile": EVENT_PROFILE,
            "correlation_id": text(task, "correlation_id"),
        });
        if !is_hex(text(request, "integration_base"), 40)
            || !is_hex(text(request, "gate_manifest_sha256"), 64)
        {
            return Err(store("Passed CI source binding changed"));
        }
        let submitted_raw = local(&c.spool_root.join(&action).join("request.json"))?;
        let submitted = strict(&submitted_raw)?;
        let submitted_keys: HashSet<&str> = submitted
            .as_object()
            .map(|object| object.keys().map(|key| key.as_str()).collect())
            .unwrap_or_default();
        let mut wanted_keys: HashSet<&str> = expected
            .as_object()
            .map(|object| object.keys().map(|key| key.as_str()).collect())
            .unwrap_or_default();
        wanted_keys.insert("bundle_sha256");
        let submitted_matches = expected
            .as_object()
            .map(|object| object.iter().all(|(key, value)| &submitted[key] == value))
            .unwrap_or(false);
        if submitted_keys != wanted_keys
            || !is_int(&submitted["version"])
            || !submitted_matches
            || !is_hex(text(&submitted, "bundle_sha256"), 64)
        {
            return Err(store("Submitted CI request changed"));
        }
        let request_sha = sha256_of(&submitted_raw);
        let root_raw = files.execute(PassProofRead::RootOwned {
            path: c.results_root.join(format!("{action}.json")),
            maximum_bytes: 262144,
        })?;
        let root = strict(&root_raw)?;
        let digest = sha256_of(&root_raw);
        let root_matches = expected
            .as_object()
            .map(|object| {
                object
                    .iter()
                    .filter(|(key, _)| key.as_str() != "project_alias")
                    .all(|(key, value)| &root[key] == value)
            })
            .unwrap_or(false);
        let checks_ok = root["checks"].as_array().is_some_and(|checks| {
            checks.len() == plan.checks.len()
                && checks.iter().enumerate().all(|(position, check)| {
                    is_int(&check["index"])
                        && check["index"].as_i64() == Some(position as i64)
                        && check["argv"] == json!(plan.checks[position])
                        && is_int(&check["returncode"])
                        && check["returncode"].as_i64() == Some(0)
                })
        });
        if !is_int(&root["version"])
            || text(&root, "status") != "passed"
            || !root["failure"].is_null()
            || root["cleanup_confirmed"].as_bool() != Some(true)
            || !root_matches
            || text(&root, "request_sha256") != request_sha
            || root["coverage"] != plan.coverage().unwrap_or(Value::Null)
            || !checks_ok
            || !is_hex(text(&root, "log_sha256"), 64)
        {
            return Err(store("Root CI receipt changed"));
        }
        let witness = protected_retry_observation(
            &plan.profile,
            text(request, "branch_scope"),
            Some(&root),
            Some(&digest),
        )
        .map_err(WorkError::store)?;
        if witness
            .as_ref()
            .is_some_and(|value| !value["failure_kind"].is_null())
        {
            return Err(store("Root CI receipt is not a clean pass witness"));
        }
        let observation_raw = local(&directory.join("observation.json"))?;
        let observation = strict(&observation_raw)?;
        let receipt = &observation["receipt"];
        let receipt_matches = expected
            .as_object()
            .map(|object| {
                object
                    .iter()
                    .filter(|(key, _)| key.as_str() != "project_alias")
                    .all(|(key, value)| &receipt[key] == value)
            })
            .unwrap_or(false);
        if text(&observation, "status") != "passed"
            || text(receipt, "provider") != "jenkins"
            || text(receipt, "job") != "forge-native-candidate"
            || text(receipt, "result") != "SUCCESS"
            || text(receipt, "check_receipt_sha256") != digest
            || receipt["cleanup_confirmed"].as_bool() != Some(true)
            || !receipt["failure"].is_null()
            || receipt["checks"] != root["checks"]
            || receipt["log_sha256"] != root["log_sha256"]
            || !receipt_matches
            || receipt["result_version"] != json!(plan.result_version())
            || receipt["coverage"] != plan.coverage().unwrap_or(Value::Null)
        {
            return Err(store("CI observation changed"));
        }
        let journal = strict(&local(&directory.join("jenkins.json"))?)?;
        let build_number = journal["receipt"]["build_number"].clone();
        let queue_ok = journal["receipt"]["queue_id"].is_null()
            || (is_int(&journal["receipt"]["queue_id"])
                && journal["receipt"]["queue_id"]
                    .as_i64()
                    .is_some_and(|n| n >= 1));
        let parameters = json!({
            "FORGE_ACTION_ID": action,
            "FORGE_WORKFLOW_ID": text(workflow, "workflow_id"),
            "FORGE_CANDIDATE_COMMIT": candidate,
            "FORGE_CANDIDATE_TREE": request["candidate_tree"],
            "FORGE_EXPECTED_MAIN": request["integration_base"],
            "FORGE_GATE_MANIFEST": request["gate_manifest_sha256"],
            "FORGE_CORRELATION_ID": text(task, "correlation_id"),
        });
        if journal["post_started"].as_bool() != Some(true)
            || !is_int(&build_number)
            || build_number.as_i64().is_none_or(|n| n < 1)
            || journal["journal"]["build_number"] != build_number
            || journal["journal"]["queue_id"] != journal["receipt"]["queue_id"]
            || journal["journal"]["parameters"] != parameters
            || !queue_ok
        {
            return Err(store("Actual Jenkins submission proof missing"));
        }
        let verification = &review["verification"];
        let finish = &review["finish_receipt"];
        let outcome = &finish["outcome"];
        let supplied = &outcome["verification"];
        let projected_ok = verification["checks"].as_array().is_some_and(|rows| {
            rows.len() == plan.checks.len()
                && rows.iter().enumerate().all(|(position, row)| {
                    let argv = &plan.checks[position];
                    row["check_id"] == json!(check_id(argv, position))
                        && row["command"] == json!(argv)
                        && text(row, "status") == "passed"
                        && text(row, "head_sha") == candidate
                })
        });
        let supplied_subset = supplied
            .as_object()
            .map(|object| {
                object
                    .iter()
                    .all(|(key, value)| &verification[key] == value)
            })
            .unwrap_or(false);
        if verification["checks_passed"].as_bool() != Some(true)
            || verification["cleanup_confirmed"].as_bool() != Some(true)
            || verification["integration_base"] != request["integration_base"]
            || text(finish, "review_id") != text(review, "review_id")
            || text(finish, "status") != "awaiting_review"
            || text(outcome, "disposition") != "awaiting_review"
            || outcome["candidate_commit"] != review["candidate_commit"]
            || outcome["gate_manifest_sha256"] != review["gate_manifest_sha256"]
            || outcome["retry_observation"]["stage_evidence_digest"] != json!(digest)
            || supplied["checks_passed"].as_bool() != Some(true)
            || supplied["cleanup_confirmed"].as_bool() != Some(true)
            || !supplied_subset
            || !projected_ok
        {
            return Err(store("Review finish does not bind the passed CI"));
        }
        let proof = json!({
            "checks_passed": true,
            "cleanup_confirmed": true,
            "check_count": plan.checks.len(),
            "action_id": action,
            "build_number": build_number,
            "helper_sha256": expected_helper_sha,
            "root_receipt_sha256": digest,
            "request_sha256": request_sha,
            "index_sha256": sha256_of(&index_raw),
            "binding_sha256": sha256_of(&binding_raw),
            "observation_sha256": sha256_of(&observation_raw),
        });
        NativePostfixPassEvidence::new(
            Uuid::parse_str(text(review, "review_id")).map_err(|e| store(&e.to_string()))?,
            Uuid::parse_str(text(task, "id")).map_err(|e| store(&e.to_string()))?,
            Uuid::parse_str(text(review, "attempt_id")).map_err(|e| store(&e.to_string()))?,
            candidate.to_string(),
            digest,
            expected_helper_sha.to_string(),
            proof,
        )
        .map_err(WorkError::store)
    }
}
