use std::path::Path;

use serde_json::{json, Map, Value};
use sha2::Digest as _;

use crate::publication::ci_contract::{CiGateContractFactory, LEGACY_PROFILE};
use crate::publication::ci_phases::EVENT_PROFILE;
use crate::publication::durable_files::{durable_json, read_private};
use crate::publication::publication_clients::PublicationError;
use crate::publication::verification::check_id;

pub const VERSION: &str = "forge-native-jenkins-v1";
pub const SCOPED_VERSION: &str = "forge-native-jenkins-v2";
pub const LOGICAL_CHECKS: [&str; 3] = ["check", "real-browser", "pr-fast-gate"];
pub const IDENTITY: [&str; 7] = [
    "owner_id",
    "project_alias",
    "task_id",
    "attempt_id",
    "review_id",
    "workflow_id",
    "correlation_id",
];

pub fn binding_version(profile: &str) -> Result<String, String> {
    CiGateContractFactory::new(profile)?;
    Ok(if profile == LEGACY_PROFILE {
        VERSION.to_string()
    } else if profile == forge_ci_common::native_policy::NATIVE_PROFILE {
        "forge-native-jenkins-v4".to_string()
    } else if profile == EVENT_PROFILE {
        "forge-native-jenkins-v3".to_string()
    } else {
        SCOPED_VERSION.to_string()
    })
}

/// The store surface the native verification drives
/// (work_worker_store.py's native CI methods).
pub trait NativeCiStorePort: Send {
    fn review_renew(&mut self, job: &Value) -> Result<bool, PublicationError>;
    fn native_ci_acquire_context(&mut self, job: &Value) -> Result<Value, PublicationError>;
    fn native_ci_binding(&mut self, job: &Value) -> Result<Value, PublicationError>;
    fn native_branch_published(
        &mut self,
        job: &Value,
        receipt: &Value,
    ) -> Result<Value, PublicationError>;
    fn native_agent_branch_published(
        &mut self,
        job: &Value,
        receipt: &Value,
    ) -> Result<Value, PublicationError>;
    fn task_branch_scope(
        &mut self,
        project_alias: &str,
        task_id: &str,
    ) -> Result<Option<Value>, PublicationError>;
    fn record_jenkins_stage_evidence(
        &mut self,
        evidence: &Value,
        chunks: &[Value],
    ) -> Result<Value, PublicationError>;
}

pub(super) fn err(code: &str) -> PublicationError {
    PublicationError::new(code)
}

pub(super) fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value.get(key).and_then(Value::as_str).unwrap_or_default()
}

pub(super) fn text_map<'a>(value: &'a Map<String, Value>, key: &str) -> &'a str {
    value.get(key).and_then(Value::as_str).unwrap_or_default()
}

pub(super) fn is_int(value: &Value) -> bool {
    value.is_i64() || value.is_u64()
}

pub(super) fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = sha2::Sha256::new();
    hasher.update(bytes);
    format!("{:x}", hasher.finalize())
}

pub(super) fn read_json(path: &Path, owner: Option<u32>) -> Result<Value, PublicationError> {
    let raw =
        read_private(path, 65_536, owner).map_err(|message| PublicationError::new(&message))?;
    serde_json::from_slice(&raw).map_err(|_| err("invalid_json"))
}

pub(super) fn write_json(path: &Path, value: &Value) -> Result<(), PublicationError> {
    durable_json(path, value, 0o600).map_err(|message| PublicationError::new(&message))
}

/// The exact sequential protected-receipt projection.
#[derive(Debug, Clone, PartialEq)]
pub struct NativeCheckAccounting {
    pub checks: Vec<Value>,
    pub failed_index: Option<usize>,
    pub complete: bool,
    pub valid: bool,
}

pub fn native_check_accounting(
    commands: &[Vec<String>],
    receipt: Option<&Value>,
) -> NativeCheckAccounting {
    let empty: Vec<Value> = commands
        .iter()
        .enumerate()
        .map(|(index, command)| {
            json!({"check_id": check_id(command, index), "status": "not_run", "command": command})
        })
        .collect();
    let invalid = NativeCheckAccounting {
        checks: empty.clone(),
        failed_index: None,
        complete: false,
        valid: false,
    };
    let Some(rows) = receipt
        .and_then(|value| value.get("checks"))
        .and_then(Value::as_array)
    else {
        return invalid;
    };
    if rows.len() > commands.len() {
        return invalid;
    }
    let mut failed: Option<usize> = None;
    for (index, row) in rows.iter().enumerate() {
        let Some(object) = row.as_object() else {
            return invalid;
        };
        let keys: Vec<&String> = object.keys().collect();
        let returncode = row.get("returncode");
        let valid_row = keys.len() == 3
            && object.contains_key("index")
            && object.contains_key("argv")
            && object.contains_key("returncode")
            && is_int(&row["index"])
            && row["index"].as_i64() == Some(index as i64)
            && row["argv"] == json!(commands[index])
            && returncode.map(is_int).unwrap_or(false)
            && returncode
                .and_then(Value::as_i64)
                .map(|code| (-255..=255).contains(&code))
                .unwrap_or(false)
            && failed.is_none();
        if !valid_row {
            return invalid;
        }
        if row["returncode"].as_i64() != Some(0) {
            failed = Some(index);
        }
    }
    let checks: Vec<Value> = empty
        .iter()
        .enumerate()
        .map(|(index, check)| {
            let mut check = check.clone();
            if index < rows.len() {
                check["status"] = json!(if rows[index]["returncode"].as_i64() == Some(0) {
                    "passed"
                } else {
                    "failed"
                });
            }
            check
        })
        .collect();
    NativeCheckAccounting {
        checks,
        failed_index: failed,
        complete: rows.len() == commands.len() && failed.is_none(),
        valid: true,
    }
}
