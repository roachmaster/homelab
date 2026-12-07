//! Offline `forge-postgres` session-routing tests for `crate::store`.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use forge_postgres::boot::DatabaseSessionFactory;
use forge_postgres::io_client::{
    SessionClient, SessionProvider, Statement, StatementClient, StatementKind, StatementResult,
    TransactionBody, TransactionMode,
};
use forge_postgres::{AdapterError, PgConfig, Tx};

use super::{BuildRow, Store, StoreError};

#[derive(Default)]
struct ScriptedState {
    modes: Vec<TransactionMode>,
    statements: Vec<(StatementKind, String)>,
    replies: VecDeque<Result<StatementResult, AdapterError>>,
}

#[derive(Clone, Default)]
struct ScriptedStudioSessions {
    state: Arc<Mutex<ScriptedState>>,
}

impl ScriptedStudioSessions {
    fn push(&self, reply: Result<StatementResult, AdapterError>) {
        self.state.lock().unwrap().replies.push_back(reply);
    }

    fn factory(&self) -> DatabaseSessionFactory {
        let mut config = PgConfig::new("forge-studio");
        config.dbname = "forge_game".to_string();
        config.user = "forge_studio_api".to_string();
        DatabaseSessionFactory::with_provider(config, Arc::new(self.clone()))
    }
}

struct ScriptedSession {
    state: Arc<Mutex<ScriptedState>>,
}

impl SessionProvider for ScriptedStudioSessions {
    fn acquire(&self) -> Result<Box<dyn SessionClient>, AdapterError> {
        Ok(Box::new(ScriptedSession {
            state: Arc::clone(&self.state),
        }))
    }
}

impl StatementClient for ScriptedSession {
    fn execute(&mut self, statement: Statement<'_>) -> Result<StatementResult, AdapterError> {
        let mut state = self.state.lock().unwrap();
        state
            .statements
            .push((statement.kind, statement.sql.to_string()));
        state
            .replies
            .pop_front()
            .unwrap_or_else(|| Err(AdapterError::Protocol("unexpected extra statement".into())))
    }
}

impl SessionClient for ScriptedSession {
    fn transaction(
        &mut self,
        mode: TransactionMode,
        body: &mut TransactionBody<'_>,
    ) -> Result<(), AdapterError> {
        self.state.lock().unwrap().modes.push(mode);
        let mut scope = Tx::new(self);
        body(&mut scope)
    }
}

fn sample_claim() -> BuildRow {
    BuildRow {
        build_id: "11111111-1111-4111-8111-111111111111".to_string(),
        node_alias: "mc".to_string(),
        project_alias: "game".to_string(),
        revision: "0123456789abcdef0123456789abcdef01234567".to_string(),
        profile: "static-web".to_string(),
        source_recipe: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
            .to_string(),
        intent_key: "intent-1".to_string(),
        state: "running".to_string(),
        attempts: 1,
        attempt_token: Some("22222222-2222-4222-8222-222222222222".to_string()),
        artifact_digest: None,
        artifact_bytes: None,
        events: Vec::new(),
    }
}

#[test]
fn status_uses_repeatable_read_and_preserves_not_found_rejection() {
    let sessions = ScriptedStudioSessions::default();
    sessions.push(Ok(StatementResult::Affected(0)));
    sessions.push(Ok(StatementResult::OptionalRow(None)));
    let store = Store::with_sessions(sessions.factory());

    let result = store.status(
        &("mc".to_string(), "game".to_string()),
        "11111111-1111-4111-8111-111111111111",
        0,
    );
    assert!(matches!(
        result,
        Err(StoreError::Rejected { status: 404, ref code }) if code == "not_found"
    ));

    let state = sessions.state.lock().unwrap();
    assert_eq!(state.modes, vec![TransactionMode::RepeatableRead]);
    assert_eq!(state.statements.len(), 2);
    assert_eq!(state.statements[0].0, StatementKind::Execute);
    assert!(state.statements[0].1.contains("lock_timeout"));
    assert_eq!(state.statements[1].0, StatementKind::OptionalRow);
    assert!(state.statements[1].1.contains("forge_game.builds"));
}

#[test]
fn renew_and_idle_claim_route_through_forge_postgres_tx() {
    let sessions = ScriptedStudioSessions::default();
    // renew: lock_timeout + UPDATE forge_game.builds -> 1 row
    sessions.push(Ok(StatementResult::Affected(0)));
    sessions.push(Ok(StatementResult::Affected(1)));
    // claim (idle): lock_timeout + expired SELECT -> [] + queued SELECT -> None
    sessions.push(Ok(StatementResult::Affected(0)));
    sessions.push(Ok(StatementResult::Rows(Vec::new())));
    sessions.push(Ok(StatementResult::OptionalRow(None)));

    let store = Store::with_sessions(sessions.factory());
    assert!(store.renew(&sample_claim()).unwrap());
    assert_eq!(store.claim().unwrap(), None);

    let state = sessions.state.lock().unwrap();
    assert_eq!(
        state.modes,
        vec![TransactionMode::Default, TransactionMode::Default]
    );
    assert_eq!(state.statements.len(), 5);
    assert!(state.statements[1].1.contains("UPDATE forge_game.builds"));
    assert!(state.statements[3].1.contains("lease_until"));
    assert!(state.statements[4].1.contains("state = 'queued'"));
}
