use serde_json::Value;

/// Fail-closed rejection when a persistent branch is owned by
/// another workflow scope.
#[derive(Debug, Clone, PartialEq)]
pub struct BranchOwnershipConflictError {
    pub message: String,
    pub code: String,
    pub active_scope_kind: Option<String>,
    pub active_scope_id: Option<String>,
    pub active_task_id: Option<String>,
    pub active_pr_url: Option<String>,
    pub reservation_epoch: Option<i64>,
    pub reservation_blocker: Option<String>,
}

impl BranchOwnershipConflictError {
    pub fn new(message: &str) -> Self {
        BranchOwnershipConflictError {
            message: message.to_string(),
            code: "branch_ownership_conflict".to_string(),
            active_scope_kind: None,
            active_scope_id: None,
            active_task_id: None,
            active_pr_url: None,
            reservation_epoch: None,
            reservation_blocker: None,
        }
    }

    pub(super) fn from_result(message: &str, code: &str, result: Option<&Value>) -> Self {
        let get = |key: &str| result.and_then(|row| row.get(key));
        BranchOwnershipConflictError {
            message: message.to_string(),
            code: code.to_string(),
            active_scope_kind: get("active_scope_kind")
                .and_then(|v| v.as_str())
                .map(str::to_string),
            active_scope_id: get("active_scope_id")
                .and_then(|v| v.as_str())
                .map(str::to_string),
            active_task_id: get("active_task_id")
                .and_then(|v| v.as_str())
                .map(str::to_string),
            active_pr_url: get("active_pr_url")
                .and_then(|v| v.as_str())
                .map(str::to_string),
            reservation_epoch: get("reservation_epoch").and_then(|v| v.as_i64()),
            reservation_blocker: get("reservation_blocker")
                .and_then(|v| v.as_str())
                .map(str::to_string),
        }
    }
}

impl std::fmt::Display for BranchOwnershipConflictError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.message)
    }
}

impl std::error::Error for BranchOwnershipConflictError {}

/// The provider's failure surface: Python ValueErrors, ownership
/// conflicts, and store failures kept distinct.
#[derive(Debug, Clone, PartialEq)]
pub enum BranchError {
    Value(String),
    Conflict(Box<BranchOwnershipConflictError>),
    Store(String),
}

impl std::fmt::Display for BranchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            BranchError::Value(message) => write!(f, "{message}"),
            BranchError::Conflict(error) => write!(f, "{}", error.message),
            BranchError::Store(message) => write!(f, "{message}"),
        }
    }
}

impl std::error::Error for BranchError {}

impl From<crate::worker::config::ConfigError> for BranchError {
    fn from(error: crate::worker::config::ConfigError) -> Self {
        BranchError::Value(error.0)
    }
}

pub(super) fn ownership_conflict(error: BranchOwnershipConflictError) -> BranchError {
    BranchError::Conflict(Box::new(error))
}

pub(super) fn value_error(message: &str) -> BranchError {
    BranchError::Value(message.to_string())
}
