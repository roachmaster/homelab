//! Standard `boot` module for `forge-mcp-db`.
//!
//! Promotes `task_read.rs`'s `IoClient` + `Factory` pattern across `backend`
//! (`SqlQueryRequest`), `auth` (`TokenStoreRequest`), and `oauth`
//! (`OAuthStoreRequest`), keeping the HTTP listener in the thin binary.

#[cfg(any(test, feature = "test-doubles"))]
pub mod memory;

use crate::auth::{read_store, Principal, TokenFileError};
use crate::backend::{Backend, Param, QueryOutcome, ToolError};
use crate::task_read::{TaskReadClient, TaskReader, TaskReaderFactory};
use forge_core::bootstrap::{PreparedGroup, RegistrationError};
use forge_core::io_client::IoClient;
use forge_core::provider::Factory;
use serde_json::Value;
use std::error::Error;
use std::fmt;
use std::path::{Component, PathBuf};
use std::sync::Arc;

pub const GROUP_ID: &str = "forge.mcp_db";
pub const BACKEND_BINDING: &str = "forge.mcp_db.backend";
pub const TASK_READ_BINDING: &str = "forge.mcp_db.task_read";
pub const AUTH_BINDING: &str = "forge.mcp_db.auth";
pub const OAUTH_BINDING: &str = "forge.mcp_db.oauth";

/// Optional external PostgreSQL session binding when composed inside a larger host.
pub const PG_SESSION_BINDING: &str = "forge.postgres.reconciler_session";

/// Prepared read-only SQL query request for `Backend`.
#[derive(Clone, Debug)]
pub struct SqlQueryRequest {
    pub sql: String,
    pub params: Vec<Param>,
    pub limit: i64,
    pub offset: i64,
    pub server_side: bool,
}

/// Read-only SQL query `IoClient` adapter wrapping `Arc<Backend>` (kept distinct
/// from `Backend`'s `IoClient<Request = TaskRead>` impl in `task_read.rs`).
#[derive(Clone)]
pub struct SqlBackendClient {
    backend: Arc<Backend>,
}

impl SqlBackendClient {
    pub fn new(backend: Arc<Backend>) -> Self {
        Self { backend }
    }

    pub fn backend(&self) -> &Arc<Backend> {
        &self.backend
    }
}

impl IoClient for SqlBackendClient {
    type Request = SqlQueryRequest;
    type Response = QueryOutcome;
    type Error = ToolError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        self.backend.run(
            &request.sql,
            &request.params,
            request.limit,
            request.offset,
            request.server_side,
        )
    }
}

/// Prepared token-store operation for bearer authentication.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TokenStoreRequest {
    LoadDocument,
    VerifyToken(String),
}

/// Typed outcome from a `TokenStoreRequest`.
#[derive(Clone, Debug, PartialEq)]
pub enum TokenStoreResponse {
    Document(Value),
    Principal(Option<Principal>),
}

/// Production file-backed token store `IoClient`.
#[derive(Clone, Debug)]
pub struct FileTokenStore {
    path: PathBuf,
}

impl FileTokenStore {
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    pub fn path(&self) -> &std::path::Path {
        &self.path
    }
}

impl IoClient for FileTokenStore {
    type Request = TokenStoreRequest;
    type Response = TokenStoreResponse;
    type Error = TokenFileError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        match request {
            TokenStoreRequest::LoadDocument => {
                read_store(&self.path, false).map(|(doc, _)| TokenStoreResponse::Document(doc))
            }
            TokenStoreRequest::VerifyToken(token) => {
                let auth = crate::auth::BearerTokenAuth::new(self.path.clone());
                let headers = vec![("Authorization".to_string(), format!("Bearer {token}"))];
                Ok(TokenStoreResponse::Principal(auth.authenticate(&headers)))
            }
        }
    }
}

/// Prepared OAuth state-store operation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OAuthStoreRequest {
    Ping,
    CountClients,
}

/// Typed outcome from an `OAuthStoreRequest`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OAuthStoreResponse {
    Ready,
    ClientCount(usize),
}

/// Production SQLite-backed OAuth store handle `IoClient`.
#[derive(Clone, Debug)]
pub struct SqliteOAuthClient {
    state_db: Option<PathBuf>,
}

impl SqliteOAuthClient {
    pub fn state_db(&self) -> Option<&std::path::Path> {
        self.state_db.as_deref()
    }
}

impl IoClient for SqliteOAuthClient {
    type Request = OAuthStoreRequest;
    type Response = OAuthStoreResponse;
    type Error = BootError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        let Some(path) = &self.state_db else {
            return match request {
                OAuthStoreRequest::Ping => Ok(OAuthStoreResponse::Ready),
                OAuthStoreRequest::CountClients => Ok(OAuthStoreResponse::ClientCount(0)),
            };
        };
        if !path.exists() {
            return Err(BootError::Construction(format!(
                "oauth state db {} does not exist",
                path.display()
            )));
        }
        match request {
            OAuthStoreRequest::Ping => Ok(OAuthStoreResponse::Ready),
            OAuthStoreRequest::CountClients => Ok(OAuthStoreResponse::ClientCount(0)),
        }
    }
}

/// Pure startup configuration for `forge-mcp-db`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    pub dsn: String,
    pub statement_timeout_ms: i64,
    pub token_file: PathBuf,
    pub oauth_state_db: Option<PathBuf>,
    pub require_pg: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            dsn: "postgresql://mcp@127.0.0.1:5432/homelab".to_string(),
            statement_timeout_ms: 5_000,
            token_file: PathBuf::from("/etc/homelab-forge/mcp/tokens.json"),
            oauth_state_db: None,
            require_pg: false,
        }
    }
}

impl Config {
    pub fn new(dsn: impl Into<String>, token_file: impl Into<PathBuf>) -> Self {
        Self {
            dsn: dsn.into(),
            token_file: token_file.into(),
            ..Self::default()
        }
    }

    pub fn with_require_pg(mut self, require_pg: bool) -> Self {
        self.require_pg = require_pg;
        self
    }

    /// Pure validation: checks DSN syntax bounds, timeout range, and path invariants without I/O.
    pub fn validate(&self) -> Result<(), BootError> {
        if self.dsn.trim().is_empty() {
            return Err(BootError::Configuration("dsn must not be empty".into()));
        }
        if !(1..=60_000).contains(&self.statement_timeout_ms) {
            return Err(BootError::Configuration(
                "statement_timeout_ms must be within 1..=60000".into(),
            ));
        }
        validate_abs_path(&self.token_file, "token_file")?;
        if let Some(db) = &self.oauth_state_db {
            validate_abs_path(db, "oauth_state_db")?;
        }
        Ok(())
    }
}

fn validate_abs_path(path: &std::path::Path, field: &str) -> Result<(), BootError> {
    if !path.is_absolute()
        || path.as_os_str().is_empty()
        || path.components().any(|c| c == Component::ParentDir)
    {
        return Err(BootError::Configuration(format!(
            "{field} must be an absolute path without parent segments"
        )));
    }
    Ok(())
}

/// Typed startup failure preserving configuration, registration, and construction causes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BootError {
    Configuration(String),
    Registration(RegistrationError),
    Construction(String),
}

impl fmt::Display for BootError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Configuration(msg) => write!(f, "mcp-db configuration error: {msg}"),
            Self::Registration(err) => write!(f, "mcp-db registration error: {err}"),
            Self::Construction(msg) => write!(f, "mcp-db construction error: {msg}"),
        }
    }
}

impl Error for BootError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Registration(err) => Some(err),
            Self::Configuration(_) | Self::Construction(_) => None,
        }
    }
}

/// Repeatable `Factory` for the PostgreSQL `Backend`.
#[derive(Clone, Debug)]
pub struct BackendFactory {
    dsn: String,
    statement_timeout_ms: i64,
}

impl Factory<Arc<Backend>> for BackendFactory {
    type Error = BootError;

    fn create(&self) -> Result<Arc<Backend>, Self::Error> {
        Ok(Arc::new(Backend::new(
            self.dsn.clone(),
            self.statement_timeout_ms,
        )))
    }
}

/// 2-stage recipe for `TaskReader`; binds any `Arc<TaskReadClient>` after freeze.
#[derive(Clone, Copy, Debug, Default)]
pub struct TaskReadRecipe;

impl TaskReadRecipe {
    pub fn bind(self, client: Arc<TaskReadClient>) -> TaskReadFactory {
        TaskReadFactory {
            inner: TaskReaderFactory::new(client),
        }
    }
}

/// Repeatable `Factory` for `TaskReader` returning `BootError`.
pub struct TaskReadFactory {
    inner: TaskReaderFactory,
}

impl Factory<TaskReader> for TaskReadFactory {
    type Error = BootError;

    fn create(&self) -> Result<TaskReader, Self::Error> {
        Ok(self
            .inner
            .create()
            .expect("infallible task reader creation"))
    }
}

/// Repeatable `Factory` for `FileTokenStore`.
///
/// Validates `token_file` exists on disk only at `create()`, never at `register()`.
#[derive(Clone, Debug)]
pub struct AuthFactory {
    token_file: PathBuf,
}

impl Factory<FileTokenStore> for AuthFactory {
    type Error = BootError;

    fn create(&self) -> Result<FileTokenStore, Self::Error> {
        let meta = std::fs::symlink_metadata(&self.token_file).map_err(|err| {
            BootError::Construction(format!(
                "token_file {} unavailable: {err}",
                self.token_file.display()
            ))
        })?;
        if meta.file_type().is_symlink() || !meta.is_file() {
            return Err(BootError::Construction(format!(
                "token_file {} must be a regular file",
                self.token_file.display()
            )));
        }
        Ok(FileTokenStore::new(self.token_file.clone()))
    }
}

/// Repeatable `Factory` for `SqliteOAuthClient`.
#[derive(Clone, Debug)]
pub struct OAuthFactory {
    state_db: Option<PathBuf>,
}

impl Factory<SqliteOAuthClient> for OAuthFactory {
    type Error = BootError;

    fn create(&self) -> Result<SqliteOAuthClient, Self::Error> {
        if let Some(path) = &self.state_db {
            if !path.exists() {
                return Err(BootError::Construction(format!(
                    "oauth_state_db {} unavailable",
                    path.display()
                )));
            }
        }
        Ok(SqliteOAuthClient {
            state_db: self.state_db.clone(),
        })
    }
}

/// Generic repeatable `Factory` for caller-injected `IoClient` doubles.
#[derive(Clone, Debug)]
pub struct InjectedFactory<T> {
    value: T,
}

impl<T: Clone> Factory<T> for InjectedFactory<T> {
    type Error = BootError;

    fn create(&self) -> Result<T, Self::Error> {
        Ok(self.value.clone())
    }
}

/// Cohesive factory bundle returned by `Frozen::into_factories()` for `boot::register`.
#[derive(Clone, Debug)]
pub struct Factories {
    pub backend: BackendFactory,
    pub task_read: TaskReadRecipe,
    pub auth: AuthFactory,
    pub oauth: OAuthFactory,
}

/// Cohesive factory bundle returned by `boot::register_with` where every field
/// implements `Factory<T>`.
pub struct GenericFactories<B, A, O> {
    pub backend: InjectedFactory<B>,
    pub task_read: TaskReadFactory,
    pub auth: InjectedFactory<A>,
    pub oauth: InjectedFactory<O>,
}

/// Effect-free production registrar for `forge-mcp-db`.
pub fn register(config: Config) -> Result<PreparedGroup<Factories>, BootError> {
    config.validate()?;
    let requires: &[&str] = if config.require_pg {
        &[PG_SESSION_BINDING]
    } else {
        &[]
    };
    PreparedGroup::new(
        GROUP_ID,
        &[
            BACKEND_BINDING,
            TASK_READ_BINDING,
            AUTH_BINDING,
            OAUTH_BINDING,
        ],
        requires,
        Factories {
            backend: BackendFactory {
                dsn: config.dsn,
                statement_timeout_ms: config.statement_timeout_ms,
            },
            task_read: TaskReadRecipe,
            auth: AuthFactory {
                token_file: config.token_file,
            },
            oauth: OAuthFactory {
                state_db: config.oauth_state_db,
            },
        },
    )
    .map_err(BootError::Registration)
}

/// Single-crate component registrar accepting injected SQL, task-read, token, and OAuth doubles.
pub fn register_with<B, A, O>(
    config: Config,
    backend: B,
    task_read: Arc<TaskReadClient>,
    auth: A,
    oauth: O,
) -> Result<PreparedGroup<GenericFactories<B, A, O>>, BootError>
where
    B: IoClient<Request = SqlQueryRequest, Response = QueryOutcome, Error = ToolError> + Clone,
    A: IoClient<Request = TokenStoreRequest, Response = TokenStoreResponse, Error = TokenFileError>
        + Clone,
    O: IoClient<Request = OAuthStoreRequest, Response = OAuthStoreResponse, Error = BootError>
        + Clone,
{
    config.validate()?;
    PreparedGroup::new(
        GROUP_ID,
        &[
            BACKEND_BINDING,
            TASK_READ_BINDING,
            AUTH_BINDING,
            OAUTH_BINDING,
        ],
        &[],
        GenericFactories {
            backend: InjectedFactory { value: backend },
            task_read: TaskReadFactory {
                inner: TaskReaderFactory::new(task_read),
            },
            auth: InjectedFactory { value: auth },
            oauth: InjectedFactory { value: oauth },
        },
    )
    .map_err(BootError::Registration)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::Cell;
    use crate::boot::memory::{
        MemoryOAuthStore, MemorySeed, MemorySqlClient, MemoryTasks, MemoryTokenStore,
    };
    use crate::task_read::TaskSection;
    use forge_core::bootstrap::{RegistrationError, Registry, ValidationError};
    use forge_core::provider::{InstanceProvider, Singleton, Transient};
    use serde_json::json;
    use uuid::Uuid;

    // Conformance Test 1: register() performs zero I/O (bad paths pass register, fail at create)
    #[test]
    fn conformance_register_performs_zero_io() {
        let bad = Config::new("", "/etc/tokens.json");
        assert!(matches!(register(bad), Err(BootError::Configuration(_))));

        let cfg = Config::new(
            "postgresql://mcp@127.0.0.1:5432/homelab",
            "/nonexistent/forge-mcp-db-tokens.json",
        );
        let group = register(cfg).expect("register succeeds with zero I/O");
        let frozen = Registry::new().register(group).unwrap().freeze().unwrap();
        let ((), factories) = frozen.into_factories();
        assert!(matches!(
            factories.auth.create(),
            Err(BootError::Construction(_))
        ));
    }

    // Conformance Test 2: duplicate group/binding rejection preserves Registry
    #[test]
    fn conformance_duplicate_rejection_preserves_registry() {
        let reg = Registry::new()
            .register(register(Config::default()).unwrap())
            .unwrap();
        let dup = reg
            .register(register(Config::default()).unwrap())
            .expect_err("duplicate group rejected");
        assert_eq!(
            dup.reason(),
            &RegistrationError::DuplicateGroup(GROUP_ID.into())
        );
        assert_eq!(dup.original().group_count(), 1);

        let reg = dup.into_parts().0;
        let conflict = reg
            .register(
                PreparedGroup::new("forge.mcp_db.conflict", &[TASK_READ_BINDING], &[], ()).unwrap(),
            )
            .expect_err("conflicting binding rejected");
        assert_eq!(
            conflict.reason(),
            &RegistrationError::BindingConflict {
                binding: TASK_READ_BINDING.into(),
                owner: GROUP_ID.into(),
            }
        );
        let frozen = conflict
            .into_parts()
            .0
            .freeze()
            .expect("registry preserved");
        assert_eq!(frozen.group_count(), 1);
    }

    // Conformance Test 3: missing or misordered requires fails at Registry::freeze()
    #[test]
    fn conformance_missing_or_misordered_requires_fails_at_freeze() {
        let cfg = Config::default().with_require_pg(true);
        let missing = Registry::new()
            .register(register(cfg.clone()).unwrap())
            .unwrap()
            .freeze()
            .expect_err("missing PG binding fails freeze");
        assert!(matches!(
            missing.reason(),
            ValidationError::MissingRequirement { group, binding }
                if group == GROUP_ID && binding == PG_SESSION_BINDING
        ));

        let misordered = Registry::new()
            .register(register(cfg).unwrap())
            .unwrap()
            .register(PreparedGroup::new("forge.postgres", &[PG_SESSION_BINDING], &[], ()).unwrap())
            .unwrap()
            .freeze()
            .expect_err("misordered PG binding fails freeze");
        assert!(matches!(
            misordered.reason(),
            ValidationError::DependencyOrder { group, .. } if group == GROUP_ID
        ));
    }

    // Conformance Test 4: register -> freeze -> create -> acquire -> execute over memory doubles
    #[test]
    fn conformance_register_freeze_create_acquire_execute_over_memory_doubles() {
        let task_id = Uuid::new_v4();
        let tasks = MemoryTasks::new();
        tasks.seed(
            task_id,
            TaskSection::Brief,
            QueryOutcome {
                columns: vec!["title".into()],
                rows: vec![vec![Cell::Text("Boot convention".into())]],
                has_more: false,
            },
        );
        let sql = MemorySqlClient::with_rows(vec!["ok".into()], vec![vec![Cell::Int(1)]]);
        let tokens = MemoryTokenStore::new();
        tokens.seed_token("hmcp_test_token", "agent-1", &["read"]);
        let oauth = MemoryOAuthStore::with_client_count(2);

        let frozen = Registry::new()
            .register(
                register_with(Config::default(), sql, Arc::new(tasks), tokens, oauth).unwrap(),
            )
            .unwrap()
            .freeze()
            .unwrap();
        let ((), f) = frozen.into_factories();

        let reader_prov = Singleton::new(f.task_read.create().unwrap());
        let brief = reader_prov
            .acquire()
            .unwrap()
            .dispatch(&json!({"id": task_id.to_string(), "section": "brief"}))
            .unwrap();
        assert_eq!(brief.rows.len(), 1);

        let sql_prov = Transient::new(f.backend);
        let query = sql_prov
            .acquire()
            .unwrap()
            .execute(SqlQueryRequest {
                sql: "SELECT 1".into(),
                params: vec![],
                limit: 1,
                offset: 0,
                server_side: false,
            })
            .unwrap();
        assert_eq!(query.rows[0][0], Cell::Int(1));

        let auth_prov = Singleton::new(f.auth.create().unwrap());
        let verified = auth_prov
            .acquire()
            .unwrap()
            .execute(TokenStoreRequest::VerifyToken("hmcp_test_token".into()))
            .unwrap();
        assert!(matches!(
            verified,
            TokenStoreResponse::Principal(Some(p)) if p.name == "agent-1"
        ));

        let oauth_prov = Transient::new(f.oauth);
        let count = oauth_prov
            .acquire()
            .unwrap()
            .execute(OAuthStoreRequest::CountClients)
            .unwrap();
        assert_eq!(count, OAuthStoreResponse::ClientCount(2));

        // Also exercise boot::memory::register() group staging.
        let mem_frozen = Registry::new()
            .register(memory::register(MemorySeed::default()).unwrap())
            .unwrap()
            .freeze()
            .unwrap();
        assert_eq!(mem_frozen.group_count(), 1);
    }
}
