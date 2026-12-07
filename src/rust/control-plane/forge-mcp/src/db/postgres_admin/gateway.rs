//! Typed database administration through verified MCP identities.

use super::{admin, rows};

use std::path::PathBuf;
use std::str::FromStr;

use forge_core::bridge::{Bridge, DispatchError, RegistryBuilder};
use forge_core::ingress::{
    AdmissionDenied, AdmissionPolicy, Envelope, Header, Payload, ResponseHeader, RouteKey,
};
use forge_core::task::Task;
use forge_postgres::boot::{AdminConfig, CrudConfig};
use forge_postgres::task::{
    AdminError, AdminInput, AdminOutcome, AdminRequest, AdminTask, CrudError, CrudOutcome,
    CrudRequest, CrudTask,
};
use serde::Deserialize;
use serde_json::{json, Value};
use tokio_postgres::config::Host;

use crate::db::auth::{header_get_all, Principal};

forge_macros::render_template!(
    "contracts/mcp_postgres_admin.yaml",
    "control-plane/forge-mcp/src/db/templates/dispatch_routes.tmpl",
    "contracts/mcp_dispatch_routes.schema.yaml",
);

#[derive(Clone)]
pub struct Config {
    admin_task: Option<AdminConfig>,
    row_task: Option<CrudConfig>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WireConfig {
    dsn: String,
    password_file: Option<PathBuf>,
    #[serde(default)]
    transport: Transport,
    #[serde(default)]
    grants: Vec<admin::Grant>,
    row_crud: Option<rows::Config>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Transport {
    #[default]
    Local,
    K3s,
}

impl std::fmt::Debug for Config {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PostgresAdminConfig")
            .field("schema_operations", &self.admin_task.is_some())
            .field("row_operations", &self.row_task.is_some())
            .finish_non_exhaustive()
    }
}

impl Config {
    pub(crate) fn load(value: &Value) -> Result<Self, &'static str> {
        let config: WireConfig = serde_json::from_value(value.clone())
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
        let admin_task = if config.grants.is_empty() {
            None
        } else {
            let grants = config
                .grants
                .into_iter()
                .map(admin::Grant::bind)
                .collect::<Result<_, _>>()?;
            Some(
                AdminConfig::new(pg.clone(), config.password_file.clone(), grants)
                    .map_err(|_| "invalid postgres_admin grant")?,
            )
        };
        let row_task = config
            .row_crud
            .map(|rows| rows.bind(pg, config.password_file))
            .transpose()?;
        Ok(Self {
            admin_task,
            row_task,
        })
    }

    pub(crate) fn assemble_admin(&self) -> Option<AdminTask> {
        self.admin_task.clone().map(admin::assemble)
    }

    pub(crate) fn assemble_rows(&self) -> Option<CrudTask> {
        self.row_task.clone().map(rows::assemble)
    }
}

pub(crate) fn valid_grant_subject(subject: &str) -> bool {
    subject
        .strip_prefix("static:")
        .is_some_and(crate::db::auth::is_token_id)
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

enum Request {
    Admin(AdminRequest),
    Crud(CrudRequest),
}

impl Payload for Request {
    type Kind = Kind;

    fn kind(&self) -> Kind {
        match self {
            Self::Admin(request) => admin::kind(request.action.operation()),
            Self::Crud(request) => rows::kind(request.action.operation()),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Failure {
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

impl From<AdminError> for Failure {
    fn from(error: AdminError) -> Self {
        match error {
            AdminError::Invalid(message) => Self::Invalid(message),
            AdminError::Unknown => Self::Unknown,
            AdminError::Denied => Self::Denied,
            AdminError::Conflict => Self::Conflict,
            AdminError::Unavailable => Self::Unavailable,
            AdminError::CommitUncertain => Self::CommitUncertain,
        }
    }
}

enum Outcome {
    Admin(AdminOutcome),
    Crud(CrudOutcome),
}

pub(crate) struct Tasks<'a> {
    pub(crate) admin: Option<&'a AdminTask>,
    pub(crate) rows: Option<&'a CrudTask>,
}

struct Context<'a> {
    tasks: Tasks<'a>,
    principal: &'a Principal,
}

struct Admission;

impl AdmissionPolicy<Context<'_>> for Admission {
    fn admit(&self, header: &Header, ctx: &Context<'_>) -> Result<(), AdmissionDenied> {
        let subject = ctx.principal.subject.as_deref().ok_or(AdmissionDenied)?;
        let kind = Kind::from_destination(header.route().destination()).ok_or(AdmissionDenied)?;
        let admitted = if let Some(operation) = kind.operation() {
            ctx.tasks
                .rows
                .is_some_and(|task| task.admits(subject, operation))
        } else {
            ctx.tasks
                .admin
                .zip(kind.admin_operation())
                .is_some_and(|(task, operation)| task.admits(subject, operation))
        };
        admitted.then_some(()).ok_or(AdmissionDenied)
    }
}

fn run(request: Request, ctx: &Context<'_>) -> Result<Outcome, Failure> {
    let subject = ctx.principal.subject.as_deref().ok_or(Failure::Denied)?;
    match request {
        Request::Admin(request) => {
            let task = ctx.tasks.admin.ok_or(Failure::Denied)?;
            task.run(AdminInput {
                subject: subject.into(),
                request,
            })
            .map(Outcome::Admin)
            .map_err(Failure::from)
        }
        Request::Crud(request) => {
            let task = ctx.tasks.rows.ok_or(Failure::Denied)?;
            rows::run(task, subject, request).map(Outcome::Crud)
        }
    }
}

fn bridge<'a>() -> Bridge<'static, Request, Context<'a>, Outcome, Failure, Admission> {
    let mut routes = RegistryBuilder::new();
    for kind in [
        Kind::CreateTable,
        Kind::AddColumn,
        Kind::DeleteRow,
        Kind::CrudCreate,
        Kind::CrudRead,
        Kind::CrudUpdate,
        Kind::CrudDelete,
    ] {
        routes
            .register(kind.route(), kind, run)
            .expect("unique PostgreSQL route");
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
    let request = if let Some(operation) = kind.admin_operation() {
        Request::Admin(admin::decode_request(operation, body).map_err(|()| INVALID)?)
    } else {
        Request::Crud(rows::decode_request(
            kind.operation().ok_or(INVALID)?,
            query,
            body,
        )?)
    };
    Ok(Envelope::new(header, request))
}

pub(crate) struct DispatchReply {
    pub(crate) status: u16,
    pub(crate) body: Value,
    pub(crate) header: Option<ResponseHeader>,
}

impl DispatchReply {
    pub(crate) fn local(status: u16, body: Value) -> Self {
        Self {
            status,
            body,
            header: None,
        }
    }
}

pub(crate) fn dispatch(
    tasks: Tasks<'_>,
    principal: &Principal,
    method: &str,
    query: Option<&str>,
    headers: &[(String, String)],
    body: &[u8],
) -> DispatchReply {
    let envelope = match envelope(method, query, headers, body) {
        Ok(envelope) => envelope,
        Err(error) => {
            let (status, body) = error.response();
            return DispatchReply::local(status, body);
        }
    };
    let ctx = Context { tasks, principal };
    let request_header = ResponseHeader::from(&envelope.header);
    let (header, (status, body)) = match bridge().dispatch(envelope, &ctx) {
        Ok(response) => (
            response.header,
            match response.payload {
                Outcome::Admin(outcome) => admin::response(outcome),
                Outcome::Crud(outcome) => rows::response(outcome),
            },
        ),
        Err(error) => (
            request_header,
            match error {
                DispatchError::Admission(_) => Failure::Denied.response(),
                DispatchError::UnknownRoute(_) => Failure::Unknown.response(),
                DispatchError::PayloadMismatch(_) => {
                    Failure::Invalid("payload does not match destination").response()
                }
                DispatchError::Handler(error) => error.response(),
            },
        ),
    };
    DispatchReply {
        status,
        body,
        header: Some(header),
    }
}

#[cfg(test)]
#[path = "tests/gateway.rs"]
mod tests;
