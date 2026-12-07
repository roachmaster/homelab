//! Typed schema administration commands and their Forge task.

use crate::manager::AdminManager;
use crate::util::quote_identifier;
use forge_core::task::Task;
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum AdminOperation {
    CreateTable,
    AddColumn,
    DeleteRow,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AdminTarget {
    pub schema: String,
    pub table: String,
}

impl AdminTarget {
    pub(crate) fn qualified(&self) -> Result<String, AdminError> {
        if self.schema.starts_with("pg_") || self.schema == "information_schema" {
            return Err(AdminError::Invalid("schema is reserved"));
        }
        Ok(format!(
            "{}.{}",
            identifier(&self.schema)?,
            identifier(&self.table)?
        ))
    }
}

pub(crate) fn identifier(value: &str) -> Result<String, AdminError> {
    quote_identifier(value).ok_or(AdminError::Invalid(
        "expected a lowercase PostgreSQL identifier",
    ))
}

#[derive(Clone, Copy)]
pub enum AdminColumnType {
    Smallint,
    Integer,
    Bigint,
    Text,
    Boolean,
    Numeric,
    Uuid,
    Date,
    Timestamp,
    Timestamptz,
    Jsonb,
}

impl AdminColumnType {
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "smallint" => Some(Self::Smallint),
            "integer" => Some(Self::Integer),
            "bigint" => Some(Self::Bigint),
            "text" => Some(Self::Text),
            "boolean" => Some(Self::Boolean),
            "numeric" => Some(Self::Numeric),
            "uuid" => Some(Self::Uuid),
            "date" => Some(Self::Date),
            "timestamp" => Some(Self::Timestamp),
            "timestamptz" => Some(Self::Timestamptz),
            "jsonb" => Some(Self::Jsonb),
            _ => None,
        }
    }

    pub(crate) fn sql(self) -> &'static str {
        match self {
            Self::Smallint => "smallint",
            Self::Integer => "integer",
            Self::Bigint => "bigint",
            Self::Text => "text",
            Self::Boolean => "boolean",
            Self::Numeric => "numeric",
            Self::Uuid => "uuid",
            Self::Date => "date",
            Self::Timestamp => "timestamp",
            Self::Timestamptz => "timestamptz",
            Self::Jsonb => "jsonb",
        }
    }
}

pub struct AdminColumn {
    pub name: String,
    pub kind: AdminColumnType,
    pub identity: bool,
    pub not_null: bool,
}

pub enum AdminKeyValue {
    Text(String),
    Integer(i64),
    Boolean(bool),
}

pub enum AdminAction {
    CreateTable {
        columns: Vec<AdminColumn>,
        primary_key: Vec<String>,
    },
    AddColumn {
        column: AdminColumn,
    },
    DeleteRow {
        key: BTreeMap<String, AdminKeyValue>,
    },
}

impl AdminAction {
    pub fn operation(&self) -> AdminOperation {
        match self {
            Self::CreateTable { .. } => AdminOperation::CreateTable,
            Self::AddColumn { .. } => AdminOperation::AddColumn,
            Self::DeleteRow { .. } => AdminOperation::DeleteRow,
        }
    }
}

pub struct AdminRequest {
    pub target: AdminTarget,
    pub action: AdminAction,
}

pub struct AdminInput {
    pub subject: String,
    pub request: AdminRequest,
}

#[derive(Debug, Eq, PartialEq)]
pub enum AdminOutcome {
    TableCreated,
    ColumnAdded,
    RowDeleted(Option<BTreeMap<String, String>>),
}

#[derive(Debug, Eq, PartialEq)]
pub enum AdminError {
    Invalid(&'static str),
    Unknown,
    Denied,
    Conflict,
    Unavailable,
    CommitUncertain,
}

pub struct AdminTask {
    manager: AdminManager,
}

impl AdminTask {
    pub(crate) fn new(manager: AdminManager) -> Self {
        Self { manager }
    }

    /// Lets the Bridge reject ungranted destinations before running the task.
    pub fn admits(&self, subject: &str, operation: AdminOperation) -> bool {
        self.manager.admits(subject, operation)
    }
}

impl Task for AdminTask {
    type Input = AdminInput;
    type Output = AdminOutcome;
    type Error = AdminError;

    fn run(&self, input: AdminInput) -> Result<AdminOutcome, AdminError> {
        self.manager.run(input)
    }
}
