//! Converts existing administration envelopes into typed PostgreSQL task inputs.

use super::gateway::{valid_grant_subject, Kind};
use crate::db::dispatch_wire::decode;
use forge_core::{bootstrap::Registry, provider::Factory};
use forge_postgres::boot::{register_admin, AdminConfig, AdminGrant};
use forge_postgres::task::{
    AdminAction, AdminColumn, AdminColumnType, AdminKeyValue, AdminOperation, AdminOutcome,
    AdminRequest, AdminTarget, AdminTask,
};
use serde::{de, Deserialize, Deserializer};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Grant {
    subject: String,
    #[serde(deserialize_with = "crate::db::dispatch_wire::object")]
    target: Target,
    destinations: BTreeSet<String>,
}

impl Grant {
    pub(super) fn bind(self) -> Result<AdminGrant, &'static str> {
        const INVALID: &str = "invalid postgres_admin grant";
        if !valid_grant_subject(&self.subject) || self.destinations.is_empty() {
            return Err(INVALID);
        }
        let operations = self
            .destinations
            .iter()
            .map(|name| {
                Kind::from_destination(name)
                    .and_then(Kind::admin_operation)
                    .ok_or(INVALID)
            })
            .collect::<Result<_, _>>()?;
        Ok(AdminGrant {
            subject: self.subject,
            target: self.target.into(),
            operations,
        })
    }
}

pub(super) fn assemble(config: AdminConfig) -> AdminTask {
    let frozen = Registry::new()
        .register(register_admin(config))
        .expect("unique admin registrar")
        .freeze()
        .expect("admin registrar has no prerequisites");
    frozen.into_factories().1.create().unwrap()
}

impl Kind {
    pub(super) fn admin_operation(self) -> Option<AdminOperation> {
        match self {
            Self::CreateTable => Some(AdminOperation::CreateTable),
            Self::AddColumn => Some(AdminOperation::AddColumn),
            Self::DeleteRow => Some(AdminOperation::DeleteRow),
            _ => None,
        }
    }
}

pub(super) fn kind(operation: AdminOperation) -> Kind {
    match operation {
        AdminOperation::CreateTable => Kind::CreateTable,
        AdminOperation::AddColumn => Kind::AddColumn,
        AdminOperation::DeleteRow => Kind::DeleteRow,
    }
}

pub(super) fn response(outcome: AdminOutcome) -> (u16, Value) {
    match outcome {
        AdminOutcome::TableCreated => (201, json!({"created": true})),
        AdminOutcome::ColumnAdded => (200, json!({"added": true})),
        AdminOutcome::RowDeleted(key) => (200, json!({"deleted": key.is_some(), "key": key})),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Target {
    schema: String,
    table: String,
}

impl From<Target> for AdminTarget {
    fn from(target: Target) -> Self {
        Self {
            schema: target.schema,
            table: target.table,
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Column {
    name: String,
    #[serde(rename = "type", deserialize_with = "column_kind")]
    kind: AdminColumnType,
    #[serde(default)]
    identity: bool,
    #[serde(default)]
    not_null: bool,
}

fn column_kind<'de, D: Deserializer<'de>>(input: D) -> Result<AdminColumnType, D::Error> {
    let name = String::deserialize(input)?;
    AdminColumnType::from_name(&name).ok_or_else(|| de::Error::custom("unsupported column type"))
}

impl From<Column> for AdminColumn {
    fn from(column: Column) -> Self {
        Self {
            name: column.name,
            kind: column.kind,
            identity: column.identity,
            not_null: column.not_null,
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateTable {
    #[serde(deserialize_with = "crate::db::dispatch_wire::object")]
    target: Target,
    #[serde(deserialize_with = "crate::db::dispatch_wire::object_list")]
    columns: Vec<Column>,
    #[serde(default)]
    primary_key: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AddColumn {
    #[serde(deserialize_with = "crate::db::dispatch_wire::object")]
    target: Target,
    #[serde(deserialize_with = "crate::db::dispatch_wire::object")]
    column: Column,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DeleteRow {
    #[serde(deserialize_with = "crate::db::dispatch_wire::object")]
    target: Target,
    #[serde(deserialize_with = "row_key")]
    key: BTreeMap<String, AdminKeyValue>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum KeyValue {
    Text(String),
    Integer(i64),
    Boolean(bool),
}

fn row_key<'de, D: Deserializer<'de>>(
    input: D,
) -> Result<BTreeMap<String, AdminKeyValue>, D::Error> {
    struct RowKey;
    impl<'de> de::Visitor<'de> for RowKey {
        type Value = BTreeMap<String, AdminKeyValue>;

        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("an object with unique primary-key column names")
        }

        fn visit_map<M: de::MapAccess<'de>>(self, mut map: M) -> Result<Self::Value, M::Error> {
            let mut key = BTreeMap::new();
            while let Some((name, value)) = map.next_entry()? {
                let value = match value {
                    KeyValue::Text(value) => AdminKeyValue::Text(value),
                    KeyValue::Integer(value) => AdminKeyValue::Integer(value),
                    KeyValue::Boolean(value) => AdminKeyValue::Boolean(value),
                };
                if key.insert(name, value).is_some() {
                    return Err(de::Error::custom("duplicate primary-key column"));
                }
            }
            Ok(key)
        }
    }
    input.deserialize_map(RowKey)
}

pub(super) fn decode_request(operation: AdminOperation, body: &[u8]) -> Result<AdminRequest, ()> {
    let (target, action) = match operation {
        AdminOperation::CreateTable => {
            let wire: CreateTable = decode(body)?;
            (
                wire.target,
                AdminAction::CreateTable {
                    columns: wire.columns.into_iter().map(AdminColumn::from).collect(),
                    primary_key: wire.primary_key,
                },
            )
        }
        AdminOperation::AddColumn => {
            let wire: AddColumn = decode(body)?;
            (
                wire.target,
                AdminAction::AddColumn {
                    column: wire.column.into(),
                },
            )
        }
        AdminOperation::DeleteRow => {
            let wire: DeleteRow = decode(body)?;
            (wire.target, AdminAction::DeleteRow { key: wire.key })
        }
    };
    Ok(AdminRequest {
        target: target.into(),
        action,
    })
}
