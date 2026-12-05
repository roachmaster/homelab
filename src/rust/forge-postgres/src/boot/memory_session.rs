//! In-memory `SessionProvider`, `SessionClient`, `StatementClient`, and
//! `DatabaseRow` fixture builders for deterministic offline `forge-postgres` tests.

use crate::boot::DatabaseSessionFactory;
use crate::config::PgConfig;
use crate::dao::DatabaseSession;
use crate::error::AdapterError;
use crate::io_client::{
    DatabaseRow, FixtureColumn, SessionClient, SessionProvider, Statement, StatementClient,
    StatementKind, StatementProvider, StatementResult, TransactionBody, TransactionClient,
    TransactionMode,
};
use crate::tx::Tx;
use chrono::{DateTime, Utc};
use serde_json::Value;
use std::collections::VecDeque;
use std::fmt;
use std::sync::{Arc, Mutex};
use tokio_postgres::types::{FromSqlOwned, IsNull, ToSql, Type};
use uuid::Uuid;

/// Recorded SQL execution captured by [`ScriptedSessionProvider`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecordedStatement {
    pub sql: String,
    pub kind: StatementKind,
    pub param_count: usize,
    pub tx_mode: Option<TransactionMode>,
}

/// Typed database/adapter error emitted by a [`ScriptedReply`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScriptedError {
    Unavailable(String),
    AccessDenied(String),
    LeaseExpired(String),
    OutcomeConflict(String),
    ResultMismatch(String),
    Protocol(String),
    Sql {
        state: Option<String>,
        message: String,
    },
}

impl ScriptedError {
    pub fn constraint(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self::Sql {
            state: Some(code.into()),
            message: message.into(),
        }
    }

    pub fn into_adapter_error(self) -> AdapterError {
        match self {
            Self::Unavailable(msg) => AdapterError::Unavailable(msg),
            Self::AccessDenied(msg) => AdapterError::AccessDenied(msg),
            Self::LeaseExpired(msg) => AdapterError::LeaseExpired(msg),
            Self::OutcomeConflict(msg) => AdapterError::OutcomeConflict(msg),
            Self::ResultMismatch(msg) => AdapterError::ResultMismatch(msg),
            Self::Protocol(msg) => AdapterError::Protocol(msg),
            Self::Sql { state, message } => AdapterError::Sql { state, message },
        }
    }
}

#[derive(Clone, Debug)]
enum StoredColumnValue {
    Null,
    Text(String),
    I16(i16),
    I32(i32),
    I64(i64),
    F64(f64),
    Bool(bool),
    Uuid(Uuid),
    Json(Value),
    TextArray(Vec<String>),
    Timestamp(DateTime<Utc>),
    Bytes(Vec<u8>),
}

#[derive(Clone, Debug)]
struct StoredColumn {
    name: String,
    pg_type: Type,
    value: StoredColumnValue,
}

impl StoredColumn {
    fn to_fixture_column(&self) -> FixtureColumn {
        match &self.value {
            StoredColumnValue::Null => FixtureColumn::null(&self.name, self.pg_type.clone()),
            StoredColumnValue::Text(v) => FixtureColumn::new(&self.name, self.pg_type.clone(), v),
            StoredColumnValue::I16(v) => FixtureColumn::new(&self.name, self.pg_type.clone(), v),
            StoredColumnValue::I32(v) => FixtureColumn::new(&self.name, self.pg_type.clone(), v),
            StoredColumnValue::I64(v) => FixtureColumn::new(&self.name, self.pg_type.clone(), v),
            StoredColumnValue::F64(v) => FixtureColumn::new(&self.name, self.pg_type.clone(), v),
            StoredColumnValue::Bool(v) => FixtureColumn::new(&self.name, self.pg_type.clone(), v),
            StoredColumnValue::Uuid(v) => FixtureColumn::new(&self.name, self.pg_type.clone(), v),
            StoredColumnValue::Json(v) => FixtureColumn::new(&self.name, self.pg_type.clone(), v),
            StoredColumnValue::TextArray(v) => {
                FixtureColumn::new(&self.name, self.pg_type.clone(), v)
            }
            StoredColumnValue::Timestamp(v) => {
                FixtureColumn::new(&self.name, self.pg_type.clone(), v)
            }
            StoredColumnValue::Bytes(v) => FixtureColumn::new(&self.name, self.pg_type.clone(), v),
        }
    }
}

/// Cloneable fixture row builder producing [`DatabaseRow`] instances via `DatabaseRow::fixture`.
#[derive(Clone, Debug, Default)]
pub struct FixtureRow {
    columns: Vec<StoredColumn>,
}

impl FixtureRow {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn text(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.columns.push(StoredColumn {
            name: name.into(),
            pg_type: Type::TEXT,
            value: StoredColumnValue::Text(value.into()),
        });
        self
    }

    pub fn opt_text(mut self, name: impl Into<String>, value: Option<&str>) -> Self {
        self.columns.push(StoredColumn {
            name: name.into(),
            pg_type: Type::TEXT,
            value: value
                .map(|s| StoredColumnValue::Text(s.to_string()))
                .unwrap_or(StoredColumnValue::Null),
        });
        self
    }

    pub fn i16(mut self, name: impl Into<String>, value: i16) -> Self {
        self.columns.push(StoredColumn {
            name: name.into(),
            pg_type: Type::INT2,
            value: StoredColumnValue::I16(value),
        });
        self
    }

    pub fn i32(mut self, name: impl Into<String>, value: i32) -> Self {
        self.columns.push(StoredColumn {
            name: name.into(),
            pg_type: Type::INT4,
            value: StoredColumnValue::I32(value),
        });
        self
    }

    pub fn opt_i32(mut self, name: impl Into<String>, value: Option<i32>) -> Self {
        self.columns.push(StoredColumn {
            name: name.into(),
            pg_type: Type::INT4,
            value: value
                .map(StoredColumnValue::I32)
                .unwrap_or(StoredColumnValue::Null),
        });
        self
    }

    pub fn i64(mut self, name: impl Into<String>, value: i64) -> Self {
        self.columns.push(StoredColumn {
            name: name.into(),
            pg_type: Type::INT8,
            value: StoredColumnValue::I64(value),
        });
        self
    }

    pub fn opt_i64(mut self, name: impl Into<String>, value: Option<i64>) -> Self {
        self.columns.push(StoredColumn {
            name: name.into(),
            pg_type: Type::INT8,
            value: value
                .map(StoredColumnValue::I64)
                .unwrap_or(StoredColumnValue::Null),
        });
        self
    }

    pub fn f64(mut self, name: impl Into<String>, value: f64) -> Self {
        self.columns.push(StoredColumn {
            name: name.into(),
            pg_type: Type::FLOAT8,
            value: StoredColumnValue::F64(value),
        });
        self
    }

    pub fn bool(mut self, name: impl Into<String>, value: bool) -> Self {
        self.columns.push(StoredColumn {
            name: name.into(),
            pg_type: Type::BOOL,
            value: StoredColumnValue::Bool(value),
        });
        self
    }

    pub fn opt_bool(mut self, name: impl Into<String>, value: Option<bool>) -> Self {
        self.columns.push(StoredColumn {
            name: name.into(),
            pg_type: Type::BOOL,
            value: value
                .map(StoredColumnValue::Bool)
                .unwrap_or(StoredColumnValue::Null),
        });
        self
    }

    pub fn uuid(mut self, name: impl Into<String>, value: Uuid) -> Self {
        self.columns.push(StoredColumn {
            name: name.into(),
            pg_type: Type::UUID,
            value: StoredColumnValue::Uuid(value),
        });
        self
    }

    pub fn opt_uuid(mut self, name: impl Into<String>, value: Option<Uuid>) -> Self {
        self.columns.push(StoredColumn {
            name: name.into(),
            pg_type: Type::UUID,
            value: value
                .map(StoredColumnValue::Uuid)
                .unwrap_or(StoredColumnValue::Null),
        });
        self
    }

    pub fn json(mut self, name: impl Into<String>, value: Value) -> Self {
        self.columns.push(StoredColumn {
            name: name.into(),
            pg_type: Type::JSONB,
            value: StoredColumnValue::Json(value),
        });
        self
    }

    pub fn opt_json(mut self, name: impl Into<String>, value: Option<Value>) -> Self {
        self.columns.push(StoredColumn {
            name: name.into(),
            pg_type: Type::JSONB,
            value: value
                .map(StoredColumnValue::Json)
                .unwrap_or(StoredColumnValue::Null),
        });
        self
    }

    pub fn text_array(mut self, name: impl Into<String>, value: Vec<String>) -> Self {
        self.columns.push(StoredColumn {
            name: name.into(),
            pg_type: Type::TEXT_ARRAY,
            value: StoredColumnValue::TextArray(value),
        });
        self
    }

    pub fn timestamp(mut self, name: impl Into<String>, value: DateTime<Utc>) -> Self {
        self.columns.push(StoredColumn {
            name: name.into(),
            pg_type: Type::TIMESTAMPTZ,
            value: StoredColumnValue::Timestamp(value),
        });
        self
    }

    pub fn opt_timestamp(mut self, name: impl Into<String>, value: Option<DateTime<Utc>>) -> Self {
        self.columns.push(StoredColumn {
            name: name.into(),
            pg_type: Type::TIMESTAMPTZ,
            value: value
                .map(StoredColumnValue::Timestamp)
                .unwrap_or(StoredColumnValue::Null),
        });
        self
    }

    pub fn null(mut self, name: impl Into<String>, pg_type: Type) -> Self {
        self.columns.push(StoredColumn {
            name: name.into(),
            pg_type,
            value: StoredColumnValue::Null,
        });
        self
    }

    pub fn bytes(mut self, name: impl Into<String>, value: Vec<u8>) -> Self {
        self.columns.push(StoredColumn {
            name: name.into(),
            pg_type: Type::BYTEA,
            value: StoredColumnValue::Bytes(value),
        });
        self
    }

    pub fn build(&self) -> DatabaseRow {
        let cols = self
            .columns
            .iter()
            .map(StoredColumn::to_fixture_column)
            .collect();
        DatabaseRow::fixture(cols)
    }
}

/// Cloneable scripted outcome for a matched or queued SQL statement.
#[derive(Clone, Debug)]
pub enum ScriptedReply {
    Rows(Vec<FixtureRow>),
    OptionalRow(Option<FixtureRow>),
    Affected(u64),
    Error(ScriptedError),
}

impl ScriptedReply {
    pub fn single_row(row: FixtureRow) -> Self {
        Self::OptionalRow(Some(row))
    }

    pub fn empty_row() -> Self {
        Self::OptionalRow(None)
    }

    pub fn json_col(value: Value) -> Self {
        Self::OptionalRow(Some(FixtureRow::new().json("j", value)))
    }

    pub fn into_result(&self, kind: StatementKind) -> Result<StatementResult, AdapterError> {
        match self {
            Self::Rows(rows) => {
                let built: Vec<DatabaseRow> = rows.iter().map(FixtureRow::build).collect();
                match kind {
                    StatementKind::Rows => Ok(StatementResult::Rows(built)),
                    StatementKind::OptionalRow => {
                        Ok(StatementResult::OptionalRow(built.into_iter().next()))
                    }
                    StatementKind::Execute => Ok(StatementResult::Affected(built.len() as u64)),
                }
            }
            Self::OptionalRow(row) => {
                let built = row.as_ref().map(FixtureRow::build);
                match kind {
                    StatementKind::OptionalRow => Ok(StatementResult::OptionalRow(built)),
                    StatementKind::Rows => Ok(StatementResult::Rows(built.into_iter().collect())),
                    StatementKind::Execute => {
                        Ok(StatementResult::Affected(u64::from(built.is_some())))
                    }
                }
            }
            Self::Affected(n) => match kind {
                StatementKind::Execute => Ok(StatementResult::Affected(*n)),
                StatementKind::OptionalRow => Ok(StatementResult::OptionalRow(None)),
                StatementKind::Rows => Ok(StatementResult::Rows(Vec::new())),
            },
            Self::Error(err) => Err(err.clone().into_adapter_error()),
        }
    }
}

type SqlHandler =
    Arc<dyn Fn(&Statement<'_>) -> Result<StatementResult, AdapterError> + Send + Sync>;

struct SqlMatcher {
    needle: String,
    handler: SqlHandler,
}

#[derive(Default)]
struct ScriptedState {
    acquire_error: Option<ScriptedError>,
    queue: VecDeque<(Option<String>, ScriptedReply)>,
    sql_queues: Vec<(String, VecDeque<ScriptedReply>)>,
    matchers: Vec<SqlMatcher>,
    auto_void_control: bool,
    fallback: Option<ScriptedReply>,
    recorded: Vec<RecordedStatement>,
    tx_modes: Vec<TransactionMode>,
}

/// Deterministic, thread-safe in-memory `SessionProvider` / `StatementProvider` /
/// `TransactionClient` double backed by `DatabaseRow::fixture`.
#[derive(Clone)]
pub struct ScriptedSessionProvider {
    state: Arc<Mutex<ScriptedState>>,
}

impl fmt::Debug for ScriptedSessionProvider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        f.debug_struct("ScriptedSessionProvider")
            .field("queued", &state.queue.len())
            .field("matchers", &state.matchers.len())
            .field("recorded", &state.recorded.len())
            .finish()
    }
}

impl Default for ScriptedSessionProvider {
    fn default() -> Self {
        Self::new()
    }
}

impl ScriptedSessionProvider {
    pub fn new() -> Self {
        Self {
            state: Arc::new(Mutex::new(ScriptedState {
                auto_void_control: true,
                ..Default::default()
            })),
        }
    }

    pub fn strict() -> Self {
        Self {
            state: Arc::new(Mutex::new(ScriptedState {
                auto_void_control: false,
                ..Default::default()
            })),
        }
    }

    pub fn with_auto_void_control(self, enabled: bool) -> Self {
        self.state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .auto_void_control = enabled;
        self
    }

    /// Supply a default reply when no queued expectation or matcher matches.
    pub fn set_fallback(&self, reply: ScriptedReply) {
        self.state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .fallback = Some(reply);
    }

    /// Force `acquire()` to fail with a typed error.
    pub fn fail_acquire(&self, error: ScriptedError) {
        self.state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .acquire_error = Some(error);
    }

    pub fn clear_acquire_error(&self) {
        self.state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .acquire_error = None;
    }

    /// Queue a single reply in FIFO order regardless of SQL text.
    pub fn push_reply(&self, reply: ScriptedReply) {
        self.state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .queue
            .push_back((None, reply));
    }

    /// Queue a reply in FIFO order asserting the executed SQL contains `sql_needle`.
    pub fn push_expect(&self, sql_needle: impl Into<String>, reply: ScriptedReply) {
        self.state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .queue
            .push_back((Some(sql_needle.into()), reply));
    }

    pub fn push_rows(&self, rows: Vec<FixtureRow>) {
        self.push_reply(ScriptedReply::Rows(rows));
    }

    pub fn push_optional(&self, row: Option<FixtureRow>) {
        self.push_reply(ScriptedReply::OptionalRow(row));
    }

    pub fn push_affected(&self, count: u64) {
        self.push_reply(ScriptedReply::Affected(count));
    }

    pub fn push_error(&self, error: ScriptedError) {
        self.push_reply(ScriptedReply::Error(error));
    }

    /// Register a FIFO sequence scoped to statements matching `needle`.
    pub fn on_sql_sequence(
        &self,
        needle: impl Into<String>,
        replies: impl IntoIterator<Item = ScriptedReply>,
    ) {
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        state
            .sql_queues
            .push((needle.into(), replies.into_iter().collect()));
    }

    /// Register a persistent SQL substring matcher (latest registration wins).
    pub fn on_sql(&self, needle: impl Into<String>, reply: ScriptedReply) {
        self.on_sql_fn(needle, move |stmt| reply.into_result(stmt.kind));
    }

    /// Register a persistent dynamic SQL handler (latest registration wins).
    pub fn on_sql_fn<F>(&self, needle: impl Into<String>, handler: F)
    where
        F: Fn(&Statement<'_>) -> Result<StatementResult, AdapterError> + Send + Sync + 'static,
    {
        self.state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .matchers
            .push(SqlMatcher {
                needle: needle.into(),
                handler: Arc::new(handler),
            });
    }

    pub fn recorded(&self) -> Vec<RecordedStatement> {
        self.state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .recorded
            .clone()
    }

    pub fn sql_log(&self) -> Vec<String> {
        self.recorded().into_iter().map(|r| r.sql).collect()
    }

    pub fn tx_modes(&self) -> Vec<TransactionMode> {
        self.state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .tx_modes
            .clone()
    }

    pub fn clear_recorded(&self) {
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        state.recorded.clear();
        state.tx_modes.clear();
    }

    pub fn assert_executed_sql(&self, needle: &str) {
        let log = self.sql_log();
        assert!(
            log.iter().any(|sql| sql.contains(needle)),
            "expected SQL containing {needle:?}, recorded: {log:#?}"
        );
    }

    /// Wrap as a [`DatabaseSessionFactory`] bypassing network & schema admission checks.
    pub fn session_factory(&self, config: &PgConfig) -> DatabaseSessionFactory {
        DatabaseSessionFactory::with_provider(config.clone(), Arc::new(self.clone()))
    }

    /// Wrap as a [`DatabaseSessionFactory`] routed through `RuntimeSessions` schema admission.
    pub fn admitted_session_factory(&self, config: &PgConfig) -> DatabaseSessionFactory {
        DatabaseSessionFactory::with_transport(config.clone(), Arc::new(self.clone()))
    }

    /// Build a [`DatabaseSession`] directly without invoking TCP sockets.
    pub fn database_session(&self, config: &PgConfig) -> DatabaseSession {
        DatabaseSession::new(
            config.clone(),
            Box::new(MemorySessionClient::new(self.clone())),
        )
    }

    fn dispatch(
        &self,
        request: Statement<'_>,
        tx_mode: Option<TransactionMode>,
    ) -> Result<StatementResult, AdapterError> {
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        state.recorded.push(RecordedStatement {
            sql: request.sql.to_string(),
            kind: request.kind,
            param_count: request.parameters.len(),
            tx_mode,
        });

        // 1. Scoped per-SQL FIFO queue (check latest registered first).
        for (needle, queue) in state.sql_queues.iter_mut().rev() {
            if request.sql.contains(needle.as_str()) {
                if let Some(reply) = queue.pop_front() {
                    return reply.into_result(request.kind);
                }
            }
        }

        // 2. Global FIFO queue.
        if let Some((expected, reply)) = state.queue.pop_front() {
            if let Some(needle) = expected {
                if !request.sql.contains(needle.as_str()) {
                    return Err(AdapterError::Protocol(format!(
                        "unexpected SQL: got `{}` expected substring `{needle}`",
                        request.sql
                    )));
                }
            }
            return reply.into_result(request.kind);
        }

        // 3. Persistent SQL matcher rules (latest wins).
        if let Some(handler) = state
            .matchers
            .iter()
            .rev()
            .find(|m| request.sql.contains(m.needle.as_str()))
            .map(|m| Arc::clone(&m.handler))
        {
            drop(state);
            return handler(&request);
        }

        // 4. Control statements (locks, savepoints, notify, SET LOCAL) when auto_void_control.
        if state.auto_void_control && is_void_control_sql(request.sql, request.kind) {
            return ScriptedReply::Affected(0).into_result(request.kind);
        }

        // 5. Fallback if configured.
        if let Some(fallback) = state.fallback.clone() {
            return fallback.into_result(request.kind);
        }

        Err(AdapterError::Protocol(format!(
            "unscripted statement ({:?}, {} params): {}",
            request.kind,
            request.parameters.len(),
            request.sql
        )))
    }
}

fn is_void_control_sql(sql: &str, kind: StatementKind) -> bool {
    if kind == StatementKind::OptionalRow
        && sql
            .trim_start()
            .starts_with("SELECT forge_schema_api.admit")
    {
        return false;
    }
    let trimmed = sql.trim_start();
    trimmed.starts_with("SAVEPOINT ")
        || trimmed.starts_with("ROLLBACK TO SAVEPOINT ")
        || trimmed.starts_with("RELEASE SAVEPOINT ")
        || trimmed.starts_with("SET LOCAL ")
        || trimmed.starts_with("SET TRANSACTION ")
        || trimmed.contains("pg_advisory_xact_lock")
        || trimmed.contains("pg_notify")
}

/// Active session client produced by [`ScriptedSessionProvider`].
pub struct MemorySessionClient {
    provider: ScriptedSessionProvider,
    tx_mode: Option<TransactionMode>,
}

impl MemorySessionClient {
    pub fn new(provider: ScriptedSessionProvider) -> Self {
        Self {
            provider,
            tx_mode: None,
        }
    }
}

impl StatementClient for MemorySessionClient {
    fn execute(&mut self, statement: Statement<'_>) -> Result<StatementResult, AdapterError> {
        self.provider.dispatch(statement, self.tx_mode)
    }
}

impl SessionClient for MemorySessionClient {
    fn transaction(
        &mut self,
        mode: TransactionMode,
        body: &mut TransactionBody<'_>,
    ) -> Result<(), AdapterError> {
        {
            let mut state = self
                .provider
                .state
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            if let Some(err) = state.acquire_error.clone() {
                return Err(err.into_adapter_error());
            }
            state.tx_modes.push(mode);
        }
        let prev = self.tx_mode.replace(mode);
        let outcome = body(&mut Tx::new(self));
        self.tx_mode = prev;
        outcome
    }
}

impl SessionProvider for ScriptedSessionProvider {
    fn acquire(&self) -> Result<Box<dyn SessionClient>, AdapterError> {
        if let Some(err) = self
            .state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .acquire_error
            .clone()
        {
            return Err(err.into_adapter_error());
        }
        Ok(Box::new(MemorySessionClient::new(self.clone())))
    }
}

impl StatementProvider for ScriptedSessionProvider {
    fn acquire(&self) -> Result<Box<dyn StatementClient>, AdapterError> {
        if let Some(err) = self
            .state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .acquire_error
            .clone()
        {
            return Err(err.into_adapter_error());
        }
        Ok(Box::new(MemorySessionClient::new(self.clone())))
    }
}

impl TransactionClient for ScriptedSessionProvider {
    fn execute(
        &self,
        mode: TransactionMode,
        body: &mut TransactionBody<'_>,
    ) -> Result<(), AdapterError> {
        let mut session = <Self as SessionProvider>::acquire(self)?;
        session.transaction(mode, body)
    }
}

/// Deterministic `PgConfig` for offline unit tests (no network/socket I/O occurs).
pub fn test_pg_config(owner: &str) -> PgConfig {
    PgConfig {
        host: "/nonexistent/pg".to_string(),
        port: 5432,
        dbname: "forge_test".to_string(),
        user: "forge_test_role".to_string(),
        password: None,
        owner: owner.to_string(),
        connect_timeout: std::time::Duration::from_secs(1),
        statement_timeout: std::time::Duration::from_secs(1),
    }
}

/// Decode a borrowed [`ToSql`] parameter from a [`Statement`] in dynamic test matchers.
pub fn decode_param<T: FromSqlOwned>(param: &(dyn ToSql + Sync), pg_type: Type) -> Option<T> {
    let mut raw = bytes::BytesMut::new();
    match param.to_sql_checked(&pg_type, &mut raw).ok()? {
        IsNull::Yes => None,
        IsNull::No => T::from_sql(&pg_type, &raw).ok(),
    }
}
