//! Scripted PostgreSQL session and transaction doubles for BDD scenarios.

use forge_postgres::error::AdapterError;
use forge_postgres::io_client::{
    DatabaseRow, FixtureColumn, SessionClient, SessionProvider, Statement, StatementClient,
    StatementKind, StatementResult, TransactionBody, TransactionClient, TransactionMode,
};
use forge_postgres::tx::Tx;
use serde_json::Value;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use tokio_postgres::types::{FromSql, IsNull, ToSql, Type};
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq)]
pub enum BoundParam {
    Text(String),
    Uuid(Uuid),
    Int4(i32),
    Int8(i64),
    Bool(bool),
    Jsonb(Value),
    TextArray(Vec<String>),
}

impl BoundParam {
    pub fn text(value: impl Into<String>) -> Self {
        Self::Text(value.into())
    }

    fn verify(&self, position: usize, actual: &(dyn ToSql + Sync)) -> Result<(), String> {
        let ty = match self {
            Self::Text(_) => Type::TEXT,
            Self::Uuid(_) => Type::UUID,
            Self::Int4(_) => Type::INT4,
            Self::Int8(_) => Type::INT8,
            Self::Bool(_) => Type::BOOL,
            Self::Jsonb(_) => Type::JSONB,
            Self::TextArray(_) => Type::TEXT_ARRAY,
        };
        let mut raw = Default::default();
        match actual.to_sql_checked(&ty, &mut raw) {
            Ok(IsNull::No) => {}
            Ok(IsNull::Yes) => {
                return Err(format!(
                    "parameter ${position}: expected non-null {ty}, got NULL"
                ));
            }
            Err(error) => {
                return Err(format!(
                    "parameter ${position}: could not encode as {ty}: {error}"
                ));
            }
        }
        let decoded = match self {
            Self::Text(_) => String::from_sql(&ty, &raw).map(Self::Text),
            Self::Uuid(_) => Uuid::from_sql(&ty, &raw).map(Self::Uuid),
            Self::Int4(_) => i32::from_sql(&ty, &raw).map(Self::Int4),
            Self::Int8(_) => i64::from_sql(&ty, &raw).map(Self::Int8),
            Self::Bool(_) => bool::from_sql(&ty, &raw).map(Self::Bool),
            Self::Jsonb(_) => Value::from_sql(&ty, &raw).map(Self::Jsonb),
            Self::TextArray(_) => Vec::<String>::from_sql(&ty, &raw).map(Self::TextArray),
        }
        .map_err(|error| format!("parameter ${position}: could not decode {ty}: {error}"))?;
        if decoded != *self {
            return Err(format!(
                "parameter ${position}: expected {self:?}, got {decoded:?}"
            ));
        }
        Ok(())
    }
}

pub struct ExpectedStatement {
    pub sql: &'static str,
    pub kind: StatementKind,
    pub params: Vec<BoundParam>,
    pub outcome: Result<StatementResult, AdapterError>,
}

impl ExpectedStatement {
    pub fn execute(sql: &'static str, params: Vec<BoundParam>, affected: u64) -> Self {
        Self {
            sql,
            kind: StatementKind::Execute,
            params,
            outcome: Ok(StatementResult::Affected(affected)),
        }
    }

    pub fn optional_row(
        sql: &'static str,
        params: Vec<BoundParam>,
        row: Option<DatabaseRow>,
    ) -> Self {
        Self {
            sql,
            kind: StatementKind::OptionalRow,
            params,
            outcome: Ok(StatementResult::OptionalRow(row)),
        }
    }

    pub fn rows(sql: &'static str, params: Vec<BoundParam>, rows: Vec<DatabaseRow>) -> Self {
        Self {
            sql,
            kind: StatementKind::Rows,
            params,
            outcome: Ok(StatementResult::Rows(rows)),
        }
    }

    pub fn error(
        sql: &'static str,
        kind: StatementKind,
        params: Vec<BoundParam>,
        error: AdapterError,
    ) -> Self {
        Self {
            sql,
            kind,
            params,
            outcome: Err(error),
        }
    }
}

pub fn jsonb_row(column: &str, value: &Value) -> DatabaseRow {
    DatabaseRow::fixture(vec![FixtureColumn::new(column, Type::JSONB, value)])
}

pub fn bool_row(column: &str, value: bool) -> DatabaseRow {
    DatabaseRow::fixture(vec![FixtureColumn::new(column, Type::BOOL, &value)])
}

pub fn uuid_row(column: &str, value: Uuid) -> DatabaseRow {
    DatabaseRow::fixture(vec![FixtureColumn::new(column, Type::UUID, &value)])
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransactionOutcome {
    Committed,
    RolledBack,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransactionRecord {
    pub mode: TransactionMode,
    pub outcome: TransactionOutcome,
    pub statements: usize,
}

#[derive(Default)]
struct ObservationLog {
    acquisitions_ok: usize,
    acquisitions_err: usize,
    transactions: Vec<TransactionRecord>,
    total_statements: usize,
    failures: Vec<String>,
}

impl ObservationLog {
    fn record_failure(&mut self, message: impl Into<String>) -> AdapterError {
        let message = message.into();
        self.failures.push(message.clone());
        AdapterError::Protocol(message)
    }
}

struct ScriptedStatementClient {
    pending: VecDeque<ExpectedStatement>,
    executed: usize,
    log: Arc<Mutex<ObservationLog>>,
}

impl ScriptedStatementClient {
    fn new(
        statements: impl IntoIterator<Item = ExpectedStatement>,
        log: Arc<Mutex<ObservationLog>>,
    ) -> Self {
        Self {
            pending: statements.into_iter().collect(),
            executed: 0,
            log,
        }
    }

    fn remaining_sql(&self) -> Vec<&'static str> {
        self.pending.iter().map(|stmt| stmt.sql).collect()
    }
}

impl StatementClient for ScriptedStatementClient {
    fn execute(&mut self, request: Statement<'_>) -> Result<StatementResult, AdapterError> {
        let Some(expected) = self.pending.pop_front() else {
            return Err(self.log.lock().unwrap().record_failure(format!(
                "unexpected statement: {:?} `{}` ({} params)",
                request.kind,
                request.sql,
                request.parameters.len()
            )));
        };
        if request.kind != expected.kind {
            return Err(self.log.lock().unwrap().record_failure(format!(
                "statement kind mismatch for `{}`: expected {:?}, got {:?}",
                expected.sql, expected.kind, request.kind
            )));
        }
        if request.sql != expected.sql {
            return Err(self.log.lock().unwrap().record_failure(format!(
                "SQL mismatch: expected `{}`, got `{}`",
                expected.sql, request.sql
            )));
        }
        if request.parameters.len() != expected.params.len() {
            return Err(self.log.lock().unwrap().record_failure(format!(
                "parameter count mismatch for `{}`: expected {}, got {}",
                expected.sql,
                expected.params.len(),
                request.parameters.len()
            )));
        }
        for (index, (expected_param, actual_param)) in expected
            .params
            .iter()
            .zip(request.parameters.iter())
            .enumerate()
        {
            if let Err(detail) = expected_param.verify(index + 1, *actual_param) {
                return Err(self
                    .log
                    .lock()
                    .unwrap()
                    .record_failure(format!("SQL `{}`: {detail}", expected.sql)));
            }
        }
        self.executed += 1;
        self.log.lock().unwrap().total_statements += 1;
        expected.outcome
    }
}

struct ExpectedTransaction {
    mode: TransactionMode,
    statements: Vec<ExpectedStatement>,
}

fn run_scripted_transaction(
    expected: ExpectedTransaction,
    mode: TransactionMode,
    body: &mut TransactionBody<'_>,
    log: &Arc<Mutex<ObservationLog>>,
) -> Result<(), AdapterError> {
    if mode != expected.mode {
        return Err(log.lock().unwrap().record_failure(format!(
            "transaction mode mismatch: expected {:?}, got {:?}",
            expected.mode, mode
        )));
    }
    let mut statements = ScriptedStatementClient::new(expected.statements, Arc::clone(log));
    let result = {
        let mut tx = Tx::new(&mut statements);
        body(&mut tx)
    };
    let outcome = if result.is_ok() {
        TransactionOutcome::Committed
    } else {
        TransactionOutcome::RolledBack
    };
    let remaining = statements.remaining_sql();
    let mut guard = log.lock().unwrap();
    guard.transactions.push(TransactionRecord {
        mode,
        outcome,
        statements: statements.executed,
    });
    if !remaining.is_empty() {
        guard.failures.push(format!(
            "unconsumed statements in transaction ({outcome:?}): {}",
            remaining.join("; ")
        ));
    }
    result
}

struct ScriptedSession {
    pending: Option<ExpectedTransaction>,
    log: Arc<Mutex<ObservationLog>>,
}

impl StatementClient for ScriptedSession {
    fn execute(&mut self, request: Statement<'_>) -> Result<StatementResult, AdapterError> {
        Err(self.log.lock().unwrap().record_failure(format!(
            "unexpected non-transactional statement on session: {:?} `{}`",
            request.kind, request.sql
        )))
    }
}

impl SessionClient for ScriptedSession {
    fn transaction(
        &mut self,
        mode: TransactionMode,
        body: &mut TransactionBody<'_>,
    ) -> Result<(), AdapterError> {
        let expected = self.pending.take().ok_or_else(|| {
            self.log
                .lock()
                .unwrap()
                .record_failure(format!("unexpected session transaction ({mode:?})"))
        })?;
        run_scripted_transaction(expected, mode, body, &self.log)
    }
}

impl Drop for ScriptedSession {
    fn drop(&mut self) {
        if self.pending.is_some() {
            self.log
                .lock()
                .unwrap()
                .failures
                .push("unconsumed transaction on dropped session".into());
        }
    }
}

#[derive(Clone, Default)]
pub struct ScriptedDatabase {
    pending: Arc<Mutex<VecDeque<Result<ExpectedTransaction, AdapterError>>>>,
    log: Arc<Mutex<ObservationLog>>,
}

impl ScriptedDatabase {
    pub fn expect_tx(
        &self,
        mode: TransactionMode,
        statements: impl IntoIterator<Item = ExpectedStatement>,
    ) {
        self.pending
            .lock()
            .unwrap()
            .push_back(Ok(ExpectedTransaction {
                mode,
                statements: statements.into_iter().collect(),
            }));
    }

    pub fn expect_acquire_error(&self, error: AdapterError) {
        self.pending.lock().unwrap().push_back(Err(error));
    }

    pub fn acquisitions_ok(&self) -> usize {
        self.log.lock().unwrap().acquisitions_ok
    }

    pub fn acquisitions_err(&self) -> usize {
        self.log.lock().unwrap().acquisitions_err
    }

    pub fn transactions(&self) -> Vec<TransactionRecord> {
        self.log.lock().unwrap().transactions.clone()
    }

    pub fn total_statements(&self) -> usize {
        self.log.lock().unwrap().total_statements
    }

    pub fn verify_consumed(&self) -> Result<(), String> {
        let pending = self.pending.lock().unwrap().len();
        let log = self.log.lock().unwrap();
        if !log.failures.is_empty() {
            return Err(log.failures.join("\n"));
        }
        if pending > 0 {
            return Err(format!("{pending} expected acquisitions were not consumed"));
        }
        Ok(())
    }

    fn acquire_expected(&self) -> Result<ExpectedTransaction, AdapterError> {
        let expected = self.pending.lock().unwrap().pop_front();
        let mut log = self.log.lock().unwrap();
        match expected {
            Some(Ok(transaction)) => {
                log.acquisitions_ok += 1;
                Ok(transaction)
            }
            Some(Err(error)) => {
                log.acquisitions_err += 1;
                Err(error)
            }
            None => Err(log.record_failure("unexpected database acquisition")),
        }
    }
}

impl SessionProvider for ScriptedDatabase {
    fn acquire(&self) -> Result<Box<dyn SessionClient>, AdapterError> {
        Ok(Box::new(ScriptedSession {
            pending: Some(self.acquire_expected()?),
            log: Arc::clone(&self.log),
        }))
    }
}

impl TransactionClient for ScriptedDatabase {
    fn execute(
        &self,
        mode: TransactionMode,
        body: &mut TransactionBody<'_>,
    ) -> Result<(), AdapterError> {
        run_scripted_transaction(self.acquire_expected()?, mode, body, &self.log)
    }
}
