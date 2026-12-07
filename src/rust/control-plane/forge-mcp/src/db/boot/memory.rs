//! In-memory test doubles for `forge-mcp-db::boot`.

use crate::db::auth::{empty_store, Principal, TokenFileError};
use crate::db::backend::{Cell, QueryOutcome, ToolError};
use crate::db::boot::{
    BootError, OAuthStoreRequest, OAuthStoreResponse, SqlQueryRequest, TokenStoreRequest,
    TokenStoreResponse, AUTH_BINDING, BACKEND_BINDING, OAUTH_BINDING, TASK_READ_BINDING,
};
use crate::db::task_read::{TaskRead, TaskSection};
use forge_core::bootstrap::PreparedGroup;
use forge_core::io_client::IoClient;
use forge_core::provider::Factory;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};
use uuid::Uuid;

pub const MEMORY_GROUP_ID: &str = "forge.mcp_db.memory";

#[derive(Clone)]
struct StoredOutcome {
    columns: Vec<String>,
    rows: Vec<Vec<Cell>>,
    has_more: bool,
}

type TaskOutcomeMap = Arc<Mutex<BTreeMap<(Uuid, &'static str), StoredOutcome>>>;

/// In-memory `TaskRead` `IoClient` double.
#[derive(Clone, Default)]
pub struct MemoryTasks {
    entries: TaskOutcomeMap,
}

impl MemoryTasks {
    pub fn new() -> Self {
        Self::default()
    }

    fn section_key(section: TaskSection) -> &'static str {
        match section {
            TaskSection::Brief => "brief",
            TaskSection::Assignment => "assignment",
            TaskSection::Metadata => "metadata",
        }
    }

    pub fn seed(&self, id: Uuid, section: TaskSection, outcome: QueryOutcome) {
        self.entries
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(
                (id, Self::section_key(section)),
                StoredOutcome {
                    columns: outcome.columns,
                    rows: outcome.rows,
                    has_more: outcome.has_more,
                },
            );
    }
}

impl IoClient for MemoryTasks {
    type Request = TaskRead;
    type Response = QueryOutcome;
    type Error = ToolError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        let entries = self.entries.lock().unwrap_or_else(|p| p.into_inner());
        match entries.get(&(request.id, Self::section_key(request.section))) {
            Some(stored) => Ok(QueryOutcome {
                columns: stored.columns.clone(),
                rows: stored.rows.clone(),
                has_more: stored.has_more,
            }),
            None => Ok(QueryOutcome {
                columns: Vec::new(),
                rows: Vec::new(),
                has_more: false,
            }),
        }
    }
}

/// In-memory SQL query `IoClient` double.
#[derive(Clone, Default)]
pub struct MemorySqlClient {
    columns: Vec<String>,
    rows: Vec<Vec<Cell>>,
    recorded_sql: Arc<Mutex<Vec<String>>>,
}

impl MemorySqlClient {
    pub fn with_rows(columns: Vec<String>, rows: Vec<Vec<Cell>>) -> Self {
        Self {
            columns,
            rows,
            recorded_sql: Arc::new(Mutex::new(Vec::new())),
        }
    }

    pub fn recorded_queries(&self) -> Vec<String> {
        self.recorded_sql
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }
}

impl IoClient for MemorySqlClient {
    type Request = SqlQueryRequest;
    type Response = QueryOutcome;
    type Error = ToolError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        self.recorded_sql
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push(request.sql);
        Ok(QueryOutcome {
            columns: self.columns.clone(),
            rows: self.rows.clone(),
            has_more: false,
        })
    }
}

/// In-memory bearer token store `IoClient` double.
#[derive(Clone, Default)]
pub struct MemoryTokenStore {
    tokens: Arc<Mutex<BTreeMap<String, Principal>>>,
}

impl MemoryTokenStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn seed_token(&self, token: &str, name: &str, scopes: &[&str]) {
        let scope_set: BTreeSet<String> = scopes.iter().map(|s| (*s).to_string()).collect();
        self.tokens
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(
                token.to_string(),
                Principal {
                    token_id: "000000000001".to_string(),
                    name: name.to_string(),
                    scopes: scope_set,
                    subject: None,
                },
            );
    }
}

impl IoClient for MemoryTokenStore {
    type Request = TokenStoreRequest;
    type Response = TokenStoreResponse;
    type Error = TokenFileError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        match request {
            TokenStoreRequest::LoadDocument => Ok(TokenStoreResponse::Document(empty_store())),
            TokenStoreRequest::VerifyToken(token) => Ok(TokenStoreResponse::Principal(
                self.tokens
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .get(&token)
                    .cloned(),
            )),
        }
    }
}

/// In-memory OAuth store `IoClient` double.
#[derive(Clone, Default)]
pub struct MemoryOAuthStore {
    clients: usize,
}

impl MemoryOAuthStore {
    pub fn with_client_count(clients: usize) -> Self {
        Self { clients }
    }
}

impl IoClient for MemoryOAuthStore {
    type Request = OAuthStoreRequest;
    type Response = OAuthStoreResponse;
    type Error = BootError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        match request {
            OAuthStoreRequest::Ping => Ok(OAuthStoreResponse::Ready),
            OAuthStoreRequest::CountClients => Ok(OAuthStoreResponse::ClientCount(self.clients)),
        }
    }
}

#[derive(Clone, Default)]
pub struct MemorySeed {
    pub backend: MemorySqlClient,
    pub tasks: MemoryTasks,
    pub auth: MemoryTokenStore,
    pub oauth: MemoryOAuthStore,
}

#[derive(Clone)]
pub struct MemoryFactory<T>(T);

impl<T: Clone> Factory<T> for MemoryFactory<T> {
    type Error = BootError;

    fn create(&self) -> Result<T, Self::Error> {
        Ok(self.0.clone())
    }
}

#[derive(Clone)]
pub struct MemoryFactories {
    pub backend: MemoryFactory<MemorySqlClient>,
    pub tasks: MemoryFactory<MemoryTasks>,
    pub auth: MemoryFactory<MemoryTokenStore>,
    pub oauth: MemoryFactory<MemoryOAuthStore>,
}

/// Stage in-memory doubles for all four `forge-mcp-db` bindings (`requires: &[]`).
pub fn register(seed: MemorySeed) -> Result<PreparedGroup<MemoryFactories>, BootError> {
    PreparedGroup::new(
        MEMORY_GROUP_ID,
        &[
            BACKEND_BINDING,
            TASK_READ_BINDING,
            AUTH_BINDING,
            OAUTH_BINDING,
        ],
        &[],
        MemoryFactories {
            backend: MemoryFactory(seed.backend),
            tasks: MemoryFactory(seed.tasks),
            auth: MemoryFactory(seed.auth),
            oauth: MemoryFactory(seed.oauth),
        },
    )
    .map_err(BootError::Registration)
}
