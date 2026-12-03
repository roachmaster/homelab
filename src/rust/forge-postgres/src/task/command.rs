//! Capability-owned CRUD inputs and committed results.

use std::collections::BTreeMap;
use uuid::Uuid;

/// Route and grant discriminator for row operations.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum CrudOperation {
    Create,
    Read,
    Update,
    Delete,
}

impl CrudOperation {
    /// Parses the names used in trusted grant configuration.
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "create" => Some(Self::Create),
            "read" => Some(Self::Read),
            "update" => Some(Self::Update),
            "delete" => Some(Self::Delete),
            _ => None,
        }
    }
}

/// Operation-specific values. Table, columns, and credentials are bound by policy.
#[derive(Debug, Eq, PartialEq)]
pub enum CrudAction {
    Create {
        id: Uuid,
        fields: BTreeMap<String, String>,
    },
    Read {
        id: Option<Uuid>,
        after: Option<Uuid>,
        limit: Option<u32>,
    },
    Update {
        id: Uuid,
        expected_revision: i64,
        fields: BTreeMap<String, String>,
    },
    Delete {
        id: Uuid,
    },
}

impl CrudAction {
    pub fn operation(&self) -> CrudOperation {
        match self {
            Self::Create { .. } => CrudOperation::Create,
            Self::Read { .. } => CrudOperation::Read,
            Self::Update { .. } => CrudOperation::Update,
            Self::Delete { .. } => CrudOperation::Delete,
        }
    }
}

#[derive(Debug, Eq, PartialEq)]
pub struct CrudRequest {
    pub resource: String,
    pub action: CrudAction,
}

/// Submitted by an authenticated host. The manager derives the owner from a grant.
pub struct CrudInput {
    pub subject: String,
    pub request: CrudRequest,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CrudRow {
    pub id: Uuid,
    pub revision: i64,
    pub fields: BTreeMap<String, String>,
}

#[derive(Debug, Eq, PartialEq)]
pub enum CrudOutcome {
    Created(CrudRow),
    Read(Vec<CrudRow>),
    Updated(CrudRow),
    Deleted(Option<Uuid>),
}

/// Safe errors for consumption by a gateway. Backend details stay private.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CrudError {
    Invalid,
    Denied,
    Conflict,
    Unavailable,
    CommitUncertain,
}
