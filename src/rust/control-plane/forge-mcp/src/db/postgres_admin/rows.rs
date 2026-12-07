//! Wire and host composition for the declared PostgreSQL row CRUD capability.

use super::gateway::{valid_grant_subject, Failure, Kind};
use crate::db::dispatch_wire::decode;
use forge_core::{bootstrap::Registry, provider::Factory, task::Task};
use forge_postgres::boot::{register_crud, CrudConfig, CrudGrant};
use forge_postgres::task::{
    CrudAction, CrudInput, CrudOperation, CrudOutcome, CrudRequest, CrudRow, CrudTask,
};
use serde::{de, Deserialize, Deserializer};
use serde_json::{json, Value};
use std::{collections::BTreeMap, path::PathBuf};
use uuid::Uuid;

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Config {
    profile: String,
    grants: Vec<Grant>,
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Grant {
    subject: String,
    resource: String,
    owner: String,
    operations: Vec<String>,
}

impl Config {
    pub(super) fn bind(
        self,
        connection: tokio_postgres::Config,
        password_file: Option<PathBuf>,
    ) -> Result<CrudConfig, &'static str> {
        let mut grants = Vec::new();
        for grant in self.grants {
            if !valid_grant_subject(&grant.subject) {
                return Err("invalid postgres_admin row CRUD subject");
            }
            let operations = grant
                .operations
                .iter()
                .map(|name| {
                    CrudOperation::from_name(name)
                        .ok_or("invalid postgres_admin row CRUD operation")
                })
                .collect::<Result<_, _>>()?;
            grants.push(CrudGrant {
                subject: grant.subject,
                resource: grant.resource,
                owner: grant.owner,
                operations,
            });
        }
        CrudConfig::new(&self.profile, connection, password_file, grants)
            .map_err(|_| "invalid postgres_admin row CRUD configuration")
    }
}

pub(super) fn assemble(config: CrudConfig) -> CrudTask {
    // One validated, statically named group with no prerequisites.
    let frozen = Registry::new()
        .register(register_crud(config))
        .expect("unique CRUD registrar")
        .freeze()
        .expect("CRUD registrar has no unbound dependencies");
    let (_, factory) = frozen.into_factories();
    factory.create().unwrap()
}

pub(super) fn run(
    task: &CrudTask,
    subject: &str,
    request: CrudRequest,
) -> Result<CrudOutcome, Failure> {
    task.run(CrudInput {
        subject: subject.into(),
        request,
    })
    .map_err(Failure::Crud)
}

fn row_json(row: CrudRow) -> Value {
    json!({ "id": row.id.to_string(), "revision": row.revision, "fields": row.fields })
}

pub(super) fn response(outcome: CrudOutcome) -> (u16, Value) {
    match outcome {
        CrudOutcome::Created(row) => (201, json!({"row": row_json(row)})),
        CrudOutcome::Read(rows) => (
            200,
            json!({"rows": rows.into_iter().map(row_json).collect::<Vec<_>>()}),
        ),
        CrudOutcome::Updated(row) => (200, json!({"row": row_json(row)})),
        CrudOutcome::Deleted(id) => (
            200,
            json!({"deleted": id.is_some(), "id": id.map(|id| id.to_string())}),
        ),
    }
}

impl Kind {
    pub(super) fn operation(self) -> Option<CrudOperation> {
        match self {
            Self::CrudCreate => Some(CrudOperation::Create),
            Self::CrudRead => Some(CrudOperation::Read),
            Self::CrudUpdate => Some(CrudOperation::Update),
            Self::CrudDelete => Some(CrudOperation::Delete),
            _ => None,
        }
    }

    pub(super) fn method(self) -> &'static str {
        match self {
            Self::CrudRead => "GET",
            Self::CrudUpdate => "PATCH",
            Self::CrudDelete => "DELETE",
            _ => "POST",
        }
    }
}

pub(super) fn kind(op: CrudOperation) -> Kind {
    match op {
        CrudOperation::Create => Kind::CrudCreate,
        CrudOperation::Read => Kind::CrudRead,
        CrudOperation::Update => Kind::CrudUpdate,
        CrudOperation::Delete => Kind::CrudDelete,
    }
}

const INVALID: Failure = Failure::Invalid("invalid PostgreSQL row CRUD payload");

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Create {
    resource: String,
    id: String,
    #[serde(deserialize_with = "fields")]
    fields: BTreeMap<String, String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Update {
    resource: String,
    id: String,
    expected_revision: i64,
    #[serde(deserialize_with = "fields")]
    fields: BTreeMap<String, String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Delete {
    resource: String,
    id: String,
}

fn fields<'de, D: Deserializer<'de>>(input: D) -> Result<BTreeMap<String, String>, D::Error> {
    struct FieldMap;
    impl<'de> de::Visitor<'de> for FieldMap {
        type Value = BTreeMap<String, String>;

        fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            formatter.write_str("an object with unique text fields")
        }

        fn visit_map<A: de::MapAccess<'de>>(self, mut access: A) -> Result<Self::Value, A::Error> {
            let mut map = BTreeMap::new();
            while let Some((field, value)) = access.next_entry()? {
                if map.insert(field, value).is_some() || map.len() > 16 {
                    return Err(de::Error::custom("duplicate or excessive CRUD fields"));
                }
            }
            Ok(map)
        }
    }
    input.deserialize_map(FieldMap)
}

pub(super) fn decode_request(
    operation: CrudOperation,
    query: Option<&str>,
    body: &[u8],
) -> Result<CrudRequest, Failure> {
    let parse_id = |value: &str| value.parse::<Uuid>().map_err(|_| INVALID);
    if operation != CrudOperation::Read && query.is_some() {
        return Err(INVALID);
    }
    let (resource, action) = match operation {
        CrudOperation::Create => {
            let input: Create = decode(body).map_err(|()| INVALID)?;
            (
                input.resource,
                CrudAction::Create {
                    id: parse_id(&input.id)?,
                    fields: input.fields,
                },
            )
        }
        CrudOperation::Read => return decode_read(query, body),
        CrudOperation::Update => {
            let input: Update = decode(body).map_err(|()| INVALID)?;
            (
                input.resource,
                CrudAction::Update {
                    id: parse_id(&input.id)?,
                    expected_revision: input.expected_revision,
                    fields: input.fields,
                },
            )
        }
        CrudOperation::Delete => {
            let input: Delete = decode(body).map_err(|()| INVALID)?;
            (
                input.resource,
                CrudAction::Delete {
                    id: parse_id(&input.id)?,
                },
            )
        }
    };
    Ok(CrudRequest { resource, action })
}

fn decode_read(query: Option<&str>, body: &[u8]) -> Result<CrudRequest, Failure> {
    let query = query
        .filter(|query| query.len() <= 512 && body.is_empty())
        .ok_or(INVALID)?;
    let mut fields = BTreeMap::new();
    for pair in query.split('&') {
        let (name, value) = pair.split_once('=').ok_or(INVALID)?;
        if !matches!(name, "resource" | "id" | "after" | "limit")
            || value.is_empty()
            || fields.insert(name, value).is_some()
        {
            return Err(INVALID);
        }
    }
    let resource = fields.get("resource").copied().ok_or(INVALID)?;
    let id = |name| {
        fields
            .get(name)
            .map(|value| value.parse::<Uuid>().map_err(|_| INVALID))
            .transpose()
    };
    let limit = fields
        .get("limit")
        .map(|value| value.parse::<u32>().map_err(|_| INVALID))
        .transpose()?;
    Ok(CrudRequest {
        resource: resource.into(),
        action: CrudAction::Read {
            id: id("id")?,
            after: id("after")?,
            limit,
        },
    })
}
