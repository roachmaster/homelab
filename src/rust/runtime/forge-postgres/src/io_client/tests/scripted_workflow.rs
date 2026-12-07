//! Scripted database I/O for real workflow and catalog consumers.

use crate::error::AdapterError;
use crate::io_client::{
    Statement, StatementClient, StatementKind, StatementProvider, StatementResult, TransactionBody,
    TransactionClient, TransactionMode,
};
use crate::tx::Tx;
use std::collections::VecDeque;
use std::sync::Mutex;

pub(crate) struct Step {
    sql: &'static str,
    kind: StatementKind,
    count: usize,
    result: StatementResult,
}

impl Step {
    pub(crate) fn new(
        sql: &'static str,
        kind: StatementKind,
        count: usize,
        result: StatementResult,
    ) -> Self {
        Self {
            sql,
            kind,
            count,
            result,
        }
    }

    pub(crate) fn execute(sql: &'static str) -> Self {
        Self::new(sql, StatementKind::Execute, 0, StatementResult::Affected(0))
    }
}

pub(crate) struct ScriptedStatements(pub(crate) VecDeque<Step>);

impl StatementClient for ScriptedStatements {
    fn execute(&mut self, request: Statement<'_>) -> Result<StatementResult, AdapterError> {
        let step = self.0.pop_front().expect("unexpected DAO statement");
        assert_eq!(request.kind, step.kind);
        assert!(
            request.sql.contains(step.sql),
            "unexpected SQL: {}",
            request.sql
        );
        assert_eq!(request.parameters.len(), step.count);
        Ok(step.result)
    }
}

impl Drop for ScriptedStatements {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            assert!(self.0.is_empty(), "unused DAO statements");
        }
    }
}

#[derive(Default)]
pub(crate) struct ScriptedTransactions {
    pending: Mutex<VecDeque<(TransactionMode, ScriptedStatements)>>,
    finished: Mutex<Vec<bool>>,
}

impl ScriptedTransactions {
    pub(crate) fn expect(&self, mode: TransactionMode, steps: impl IntoIterator<Item = Step>) {
        self.pending
            .lock()
            .unwrap()
            .push_back((mode, ScriptedStatements(steps.into_iter().collect())));
    }

    pub(crate) fn finished(&self) -> Vec<bool> {
        self.finished.lock().unwrap().clone()
    }
}

impl TransactionClient for ScriptedTransactions {
    fn execute(
        &self,
        mode: TransactionMode,
        body: &mut TransactionBody<'_>,
    ) -> Result<(), AdapterError> {
        let (expected, mut steps) = self
            .pending
            .lock()
            .unwrap()
            .pop_front()
            .expect("unexpected transaction");
        assert_eq!(mode, expected);
        let result = body(&mut Tx::new(&mut steps));
        self.finished.lock().unwrap().push(result.is_ok());
        result
    }
}

#[derive(Default)]
pub(crate) struct ScriptedReads(Mutex<VecDeque<ScriptedStatements>>);

impl ScriptedReads {
    pub(crate) fn expect(&self, steps: impl IntoIterator<Item = Step>) {
        self.0
            .lock()
            .unwrap()
            .push_back(ScriptedStatements(steps.into_iter().collect()));
    }
}

impl StatementProvider for ScriptedReads {
    fn acquire(&self) -> Result<Box<dyn StatementClient>, AdapterError> {
        Ok(Box::new(
            self.0
                .lock()
                .unwrap()
                .pop_front()
                .expect("unexpected read scope"),
        ))
    }
}
