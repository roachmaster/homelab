//! Typed database administration through verified MCP identities.

mod db;
mod rows;

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::str::FromStr;

use forge_core::bridge::{Bridge, DispatchError, RegistryBuilder};
use forge_core::ingress::{AdmissionDenied, AdmissionPolicy, Envelope, Header, Payload, RouteKey};
use forge_postgres::boot::CrudConfig;
use forge_postgres::task::{CrudError, CrudOutcome, CrudRequest, CrudTask};
use serde::Deserialize;
use serde_json::{json, Value};
use tokio_postgres::config::Host;

use crate::auth::{header_get_all, Principal};
use crate::dispatch_wire::decode;

forge_macros::render_template!(
    "contracts/mcp_postgres_admin.yaml",
    "forge-mcp-db/templates/dispatch_routes.tmpl",
    "contracts/mcp_dispatch_routes.schema.yaml",
);

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    dsn: String,
    password_file: Option<PathBuf>,
    #[serde(default)]
    transport: Transport,
    #[serde(default)]
    grants: Vec<Grant>,
    row_crud: Option<rows::Config>,
    #[serde(skip)]
    row_task: Option<CrudConfig>,
}

#[derive(Clone, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Transport {
    #[default]
    Local,
    K3s,
}

impl std::fmt::Debug for Config {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PostgresAdminConfig")
            .field("grant_count", &self.grants.len())
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Grant {
    subject: String,
    #[serde(deserialize_with = "crate::dispatch_wire::object")]
    target: Target,
    destinations: BTreeSet<String>,
}

impl Config {
    pub(crate) fn load(value: &Value) -> Result<Self, &'static str> {
        let mut config: Self = serde_json::from_value(value.clone())
            .map_err(|_| "postgres_admin requires a DSN and explicit grants")?;
        let pg = tokio_postgres::Config::from_str(&config.dsn)
            .map_err(|_| "invalid postgres_admin DSN")?;
        let [host] = pg.get_hosts() else {
            return Err("postgres_admin requires one local PostgreSQL host");
        };
        let correct_host = match (&config.transport, host) {
            (Transport::Local, Host::Unix(path)) => path.is_absolute(),
            (Transport::Local, Host::Tcp(host)) => matches!(host.as_str(), "127.0.0.1" | "::1"),
            (Transport::K3s, Host::Tcp(host)) => {
                is_service_dns(host)
                    && config
                        .password_file
                        .as_ref()
                        .is_some_and(|file| file.is_absolute())
            }
            _ => false,
        };
        if !correct_host
            || !pg.get_hostaddrs().is_empty()
            || pg.get_user().is_none()
            || pg.get_dbname().is_none()
            || config
                .password_file
                .as_ref()
                .is_some_and(|file| !file.is_absolute())
            || config.password_file.is_some() && pg.get_password().is_some()
        {
            return Err("postgres_admin requires a local host or K3s Service DNS with a password file, database and dedicated user");
        }
        if config.grants.is_empty() && config.row_crud.is_none() {
            return Err("postgres_admin requires at least one grant");
        }
        for grant in &config.grants {
            if !valid_grant_subject(&grant.subject)
                || grant.target.qualified().is_err()
                || grant.destinations.is_empty()
                || grant.destinations.iter().any(|name| {
                    Kind::from_destination(name).is_none_or(|kind| kind.operation().is_some())
                })
            {
                return Err("invalid postgres_admin grant");
            }
        }
        config.row_task = config
            .row_crud
            .take()
            .map(|rows| rows.bind(pg, config.password_file.clone()))
            .transpose()?;
        Ok(config)
    }

    pub(crate) fn assemble_rows(&self) -> Option<CrudTask> {
        self.row_task.clone().map(rows::assemble)
    }
}

fn valid_grant_subject(subject: &str) -> bool {
    subject
        .strip_prefix("static:")
        .is_some_and(crate::auth::is_token_id)
        || subject.strip_prefix("oauth:").is_some_and(|id| {
            !id.is_empty()
                && id.len() <= 128
                && id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
        })
}

fn is_service_dns(host: &str) -> bool {
    let short = host.strip_suffix(".cluster.local").unwrap_or(host);
    let Some((service, namespace)) = short
        .strip_suffix(".svc")
        .and_then(|host| host.split_once('.'))
    else {
        return false;
    };
    [service, namespace].into_iter().all(|label| {
        !label.is_empty()
            && label.len() <= 63
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
    })
}

#[derive(Clone, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Target {
    schema: String,
    table: String,
}

impl Target {
    fn qualified(&self) -> Result<String, Failure> {
        if self.schema.starts_with("pg_") || self.schema == "information_schema" {
            return Err(Failure::Invalid("schema is reserved"));
        }
        Ok(format!(
            "{}.{}",
            identifier(&self.schema)?,
            identifier(&self.table)?
        ))
    }
}

fn identifier(input: &str) -> Result<String, Failure> {
    let mut bytes = input.bytes();
    if input.len() <= 63
        && bytes
            .next()
            .is_some_and(|b| b.is_ascii_lowercase() || b == b'_')
        && bytes.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
    {
        Ok(format!("\"{input}\""))
    } else {
        Err(Failure::Invalid(
            "expected a lowercase PostgreSQL identifier",
        ))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateTable {
    #[serde(deserialize_with = "crate::dispatch_wire::object")]
    target: Target,
    #[serde(deserialize_with = "crate::dispatch_wire::object_list")]
    columns: Vec<db::Column>,
    #[serde(default)]
    primary_key: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AddColumn {
    #[serde(deserialize_with = "crate::dispatch_wire::object")]
    target: Target,
    #[serde(deserialize_with = "crate::dispatch_wire::object")]
    column: db::Column,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DeleteRow {
    #[serde(deserialize_with = "crate::dispatch_wire::object")]
    target: Target,
    key: db::RowKey,
}

enum Request {
    CreateTable(CreateTable),
    AddColumn(AddColumn),
    DeleteRow(DeleteRow),
    Crud(CrudRequest),
}

impl Payload for Request {
    type Kind = Kind;

    fn kind(&self) -> Kind {
        match self {
            Self::CreateTable(_) => Kind::CreateTable,
            Self::AddColumn(_) => Kind::AddColumn,
            Self::DeleteRow(_) => Kind::DeleteRow,
            Self::Crud(request) => rows::kind(request.action.operation()),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Failure {
    Invalid(&'static str),
    Unknown,
    Denied,
    Conflict,
    Unavailable,
    CommitUncertain,
    MethodNotAllowed,
    Crud(CrudError),
}

impl Failure {
    fn response(&self) -> (u16, Value) {
        let (status, error) = match self {
            Self::Invalid(message) => (400, *message),
            Self::Unknown => (404, "unknown PostgreSQL destination or target"),
            Self::Denied => (403, "PostgreSQL operation denied"),
            Self::Conflict => (409, "PostgreSQL operation conflicts with database state"),
            Self::Unavailable => (503, "PostgreSQL admin database unavailable"),
            Self::CommitUncertain => (
                503,
                "PostgreSQL commit outcome unknown; inspect before retrying",
            ),
            Self::MethodNotAllowed => (405, "method_not_allowed"),
            Self::Crud(CrudError::Invalid) => (400, "invalid PostgreSQL row CRUD request"),
            Self::Crud(CrudError::Denied) => return Self::Denied.response(),
            Self::Crud(CrudError::Conflict) => return Self::Conflict.response(),
            Self::Crud(CrudError::Unavailable) => return Self::Unavailable.response(),
            Self::Crud(CrudError::CommitUncertain) => return Self::CommitUncertain.response(),
        };
        (status, json!({"error": error}))
    }
}

enum Outcome {
    TableCreated,
    ColumnAdded,
    RowDeleted(Option<BTreeMap<String, String>>),
    Crud(CrudOutcome),
}

struct Context<'a> {
    config: &'a Config,
    principal: &'a Principal,
    rows: Option<&'a CrudTask>,
}

impl Context<'_> {
    fn authorize(&self, kind: Kind, target: &Target) -> Result<(), Failure> {
        let route = kind.route();
        if self.config.grants.iter().any(|grant| {
            self.principal.subject.as_ref() == Some(&grant.subject)
                && &grant.target == target
                && grant.destinations.contains(route.destination())
        }) {
            Ok(())
        } else {
            Err(Failure::Denied)
        }
    }
}

struct Admission;

impl AdmissionPolicy<Context<'_>> for Admission {
    fn admit(&self, header: &Header, ctx: &Context<'_>) -> Result<(), AdmissionDenied> {
        if let Some(operation) =
            Kind::from_destination(header.route().destination()).and_then(Kind::operation)
        {
            return ctx
                .rows
                .zip(ctx.principal.subject.as_deref())
                .filter(|(task, subject)| task.admits(subject, operation))
                .map(|_| ())
                .ok_or(AdmissionDenied);
        }
        if ctx.config.grants.iter().any(|grant| {
            ctx.principal.subject.as_ref() == Some(&grant.subject)
                && grant.destinations.contains(header.route().destination())
        }) {
            Ok(())
        } else {
            Err(AdmissionDenied)
        }
    }
}

fn bridge<'a>() -> Bridge<'static, Request, Context<'a>, Outcome, Failure, Admission> {
    let mut routes = RegistryBuilder::new();
    routes
        .register(
            Kind::CreateTable.route(),
            Kind::CreateTable,
            |request, ctx: &Context<'_>| {
                let Request::CreateTable(request) = request else {
                    unreachable!()
                };
                ctx.authorize(Kind::CreateTable, &request.target)?;
                db::create_table(ctx.config, request)?;
                Ok(Outcome::TableCreated)
            },
        )
        .expect("unique create-table route");
    routes
        .register(Kind::AddColumn.route(), Kind::AddColumn, |request, ctx| {
            let Request::AddColumn(request) = request else {
                unreachable!()
            };
            ctx.authorize(Kind::AddColumn, &request.target)?;
            db::add_column(ctx.config, request)?;
            Ok(Outcome::ColumnAdded)
        })
        .expect("unique add-column route");
    routes
        .register(Kind::DeleteRow.route(), Kind::DeleteRow, |request, ctx| {
            let Request::DeleteRow(request) = request else {
                unreachable!()
            };
            ctx.authorize(Kind::DeleteRow, &request.target)?;
            db::delete_row(ctx.config, request).map(Outcome::RowDeleted)
        })
        .expect("unique delete-row route");
    for kind in [
        Kind::CrudCreate,
        Kind::CrudRead,
        Kind::CrudUpdate,
        Kind::CrudDelete,
    ] {
        routes
            .register(kind.route(), kind, |request, ctx| {
                let Request::Crud(request) = request else {
                    unreachable!()
                };
                let (task, subject) = ctx
                    .rows
                    .zip(ctx.principal.subject.as_deref())
                    .ok_or(Failure::Denied)?;
                rows::run(task, subject, request).map(Outcome::Crud)
            })
            .expect("unique CRUD route");
    }
    Bridge::new(routes.freeze(), Admission)
}

fn envelope(
    method: &str,
    query: Option<&str>,
    headers: &[(String, String)],
    body: &[u8],
) -> Result<Envelope<Request>, Failure> {
    const INVALID: Failure = Failure::Invalid("invalid Forge dispatch metadata or payload");
    const ROUTING_HEADERS: [&str; 5] = [
        "forge-envelope-version",
        "forge-contract-version",
        "forge-destination",
        "forge-request-id",
        "forge-correlation-id",
    ];
    if headers.iter().any(|(name, _)| {
        let lower = name.to_ascii_lowercase();
        lower.starts_with("forge-") && !ROUTING_HEADERS.contains(&lower.as_str())
    }) {
        return Err(INVALID);
    }
    let single = |name| match header_get_all(headers, name).as_slice() {
        [value] if !value.contains(',') => Ok(*value),
        _ => Err(INVALID),
    };
    if single("Forge-Envelope-Version")? != "1" || single("Forge-Contract-Version")? != "1" {
        return Err(INVALID);
    }
    let kind = Kind::from_destination(single("Forge-Destination")?).ok_or(Failure::Unknown)?;
    if kind.method() != method {
        return Err(Failure::MethodNotAllowed);
    }
    let mut header = Header::new(kind.route(), single("Forge-Request-Id")?).map_err(|_| INVALID)?;
    if !header_get_all(headers, "Forge-Correlation-Id").is_empty() {
        header = header
            .with_correlation_id(single("Forge-Correlation-Id")?)
            .map_err(|_| INVALID)?;
    }
    let request = match kind {
        Kind::CreateTable => Request::CreateTable(decode(body).map_err(|()| INVALID)?),
        Kind::AddColumn => Request::AddColumn(decode(body).map_err(|()| INVALID)?),
        Kind::DeleteRow => Request::DeleteRow(decode(body).map_err(|()| INVALID)?),
        Kind::CrudCreate | Kind::CrudRead | Kind::CrudUpdate | Kind::CrudDelete => Request::Crud(
            rows::decode_request(kind.operation().ok_or(INVALID)?, query, body)?,
        ),
    };
    Ok(Envelope::new(header, request))
}

pub(crate) fn dispatch(
    config: &Config,
    rows: Option<&CrudTask>,
    principal: &Principal,
    method: &str,
    query: Option<&str>,
    headers: &[(String, String)],
    body: &[u8],
) -> (u16, Value) {
    let envelope = match envelope(method, query, headers, body) {
        Ok(envelope) => envelope,
        Err(error) => return error.response(),
    };
    let ctx = Context {
        config,
        principal,
        rows,
    };
    match bridge()
        .dispatch(envelope, &ctx)
        .map(|response| response.payload)
    {
        Ok(Outcome::TableCreated) => (201, json!({"created": true})),
        Ok(Outcome::ColumnAdded) => (200, json!({"added": true})),
        Ok(Outcome::RowDeleted(key)) => (200, json!({"deleted": key.is_some(), "key": key})),
        Ok(Outcome::Crud(outcome)) => rows::response(outcome),
        Err(DispatchError::Admission(_)) => Failure::Denied.response(),
        Err(DispatchError::UnknownRoute(_)) => Failure::Unknown.response(),
        Err(DispatchError::PayloadMismatch(_)) => {
            Failure::Invalid("payload does not match destination").response()
        }
        Err(DispatchError::Handler(error)) => error.response(),
    }
}

#[cfg(test)]
#[path = "test.rs"]
mod tests;
