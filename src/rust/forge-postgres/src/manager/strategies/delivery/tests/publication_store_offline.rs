//! Offline ScriptedSessionProvider tests for PgNativeCiStore, PgPublicationStore,
//! PgPublicationListener, and RetryingPublicationListener.

use super::*;
use crate::boot::memory::{
    test_pg_config, FixtureRow, ScriptedError, ScriptedReply, ScriptedSessionProvider,
};
use forge_work::publication::publication::PublicationListenerPort;
use std::collections::VecDeque;
use std::sync::Mutex;

struct FakeWakeSub(VecDeque<Wake>);

impl WakeSubscription for FakeWakeSub {
    fn wait(&mut self, _timeout: std::time::Duration) -> Wake {
        self.0.pop_front().unwrap_or(Wake::Timeout)
    }
}

struct FakeWakeProvider {
    sub_outcomes: Mutex<VecDeque<Result<VecDeque<Wake>, AdapterError>>>,
}

impl FakeWakeProvider {
    fn new(outcomes: Vec<Result<Vec<Wake>, AdapterError>>) -> Self {
        Self {
            sub_outcomes: Mutex::new(
                outcomes
                    .into_iter()
                    .map(|r| r.map(|v| v.into_iter().collect()))
                    .collect(),
            ),
        }
    }
}

impl WakeProvider for FakeWakeProvider {
    fn subscribe(&self) -> Result<Box<dyn WakeSubscription>, AdapterError> {
        let next = self
            .sub_outcomes
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| Err(AdapterError::Unavailable("eof".into())));
        Ok(Box::new(FakeWakeSub(next?)))
    }
}

#[test]
fn native_ci_store_covers_context_validation_branch_events_and_evidence() {
    let sessions = ScriptedSessionProvider::new();
    let mut store =
        PgNativeCiStore::with_sessions(sessions.session_factory(&test_pg_config("codex")));

    let review_id = Uuid::new_v4().to_string();
    let task_id = Uuid::new_v4().to_string();
    let attempt_id = Uuid::new_v4().to_string();
    let lease_token = Uuid::new_v4().to_string();
    let wf_id = Uuid::new_v4().to_string();
    let corr_id = Uuid::new_v4().to_string();
    let event_id = Uuid::new_v4().to_string();

    let job = json!({
        "version": 1,
        "project_alias": "homelab",
        "review_id": review_id,
        "task_id": task_id,
        "attempt_id": attempt_id,
        "lease_token": lease_token,
    });

    sessions.on_sql(
        "review_renew",
        ScriptedReply::single_row(FixtureRow::new().bool("r", true)),
    );
    assert!(store.review_renew(&job).unwrap());

    let ctx_active = json!({
        "version": 1,
        "owner_id": "codex",
        "project_alias": "homelab",
        "task_id": task_id,
        "attempt_id": attempt_id,
        "review_id": review_id,
        "workflow_id": wf_id,
        "correlation_id": corr_id,
        "candidate_commit": "a".repeat(40),
        "active": true,
        "state": "active",
    });
    sessions.on_sql(
        "native_ci_context",
        ScriptedReply::json_col(ctx_active.clone()),
    );
    assert_eq!(store.native_ci_acquire_context(&job).unwrap(), ctx_active);

    // Inactive source accepted by binding() but rejected by acquire_context()
    let mut ctx_inactive = ctx_active.clone();
    ctx_inactive["active"] = json!(false);
    ctx_inactive["state"] = json!("cancelled");
    sessions.on_sql(
        "native_ci_status",
        ScriptedReply::json_col(ctx_inactive.clone()),
    );
    assert_eq!(store.native_ci_binding(&job).unwrap(), ctx_inactive);

    sessions.on_sql("native_ci_context", ScriptedReply::json_col(ctx_inactive));
    assert!(store.native_ci_acquire_context(&job).is_err());

    // Invalid job shape / version / bad response shape
    assert!(store.native_ci_binding(&json!("bad")).is_err());
    assert!(store.native_ci_binding(&json!({"version": 2})).is_err());
    sessions.on_sql(
        "native_ci_status",
        ScriptedReply::json_col(json!({"bad": 1})),
    );
    assert!(store.native_ci_binding(&job).is_err());

    // Branch published + agent branch published
    let ack = json!({"event_id": event_id, "correlation_id": corr_id});
    sessions.on_sql(
        "native_branch_published",
        ScriptedReply::json_col(ack.clone()),
    );
    assert_eq!(
        store
            .native_branch_published(&job, &json!({"ok": 1}))
            .unwrap(),
        ack
    );
    sessions.on_sql(
        "native_agent_branch_published",
        ScriptedReply::json_col(ack.clone()),
    );
    assert_eq!(
        store
            .native_agent_branch_published(&job, &json!({"ok": 1}))
            .unwrap(),
        ack
    );
    assert!(store.native_branch_published(&job, &json!(1)).is_err());
    sessions.on_sql(
        "native_branch_published",
        ScriptedReply::json_col(json!({"bad": 1})),
    );
    assert!(store.native_branch_published(&job, &json!({})).is_err());

    // Task branch scope & stage evidence
    sessions.on_sql(
        "task_branch_scope",
        ScriptedReply::json_col(json!({"scope": "s"})),
    );
    assert!(store
        .task_branch_scope("homelab", &task_id)
        .unwrap()
        .is_some());
    assert!(store.task_branch_scope("bad!", &task_id).is_err());

    sessions.on_sql(
        "record_jenkins_stage_evidence",
        ScriptedReply::json_col(json!({"saved": 1})),
    );
    assert_eq!(
        store
            .record_jenkins_stage_evidence(&json!({"s": 1}), &[json!({})])
            .unwrap(),
        json!({"saved": 1})
    );
    assert!(store.record_jenkins_stage_evidence(&json!(1), &[]).is_err());
}

#[test]
fn publication_store_and_retrying_listener_cover_all_paths() {
    let sessions = ScriptedSessionProvider::new();
    let store =
        PgPublicationStore::with_sessions(sessions.session_factory(&test_pg_config("codex")));

    sessions.on_sql(
        "forge_coding_reconciler_api.",
        ScriptedReply::json_col(json!({"j": 1})),
    );
    assert!(store.publication_claim("w1").unwrap().is_some());
    assert!(store
        .publication_claim_for_branch_policy("w1")
        .unwrap()
        .is_some());
    assert!(store.review_claim("w1").unwrap().is_some());
    assert!(store
        .review_claim_for_branch_policy("w1")
        .unwrap()
        .is_some());
    assert!(store.merge_claim("w1").unwrap().is_some());
    assert!(store.publication_claim("bad id!").is_err());

    let pub_job = json!({
        "publication_id": Uuid::new_v4().to_string(),
        "lease_token": Uuid::new_v4().to_string(),
    });
    sessions.on_sql(
        "publication_renew",
        ScriptedReply::single_row(FixtureRow::new().bool("r", true)),
    );
    assert!(store.publication_renew(&pub_job).unwrap());

    sessions.on_sql(
        "publication_finish",
        ScriptedReply::json_col(json!({"status": "published"})),
    );
    assert_eq!(
        store
            .publication_finish(
                &pub_job,
                "published",
                "done",
                Some("feature/codex"),
                Some(&"a".repeat(40)),
                Some("https://example/pr/1"),
            )
            .unwrap(),
        json!({"status": "published"})
    );
    assert!(store
        .publication_finish(&pub_job, "invalid", "ok", None, None, None)
        .is_err());
    assert!(store
        .publication_finish(&pub_job, "failed", "nul\0byte", None, None, None)
        .is_err());

    sessions.fail_acquire(ScriptedError::Unavailable("pg down".into()));
    assert!(store.publication_claim("w1").is_err());

    // Listener with fake WakeProvider (subscribe fail, signal, timeout, disconnected)
    let fake_wake = std::sync::Arc::new(FakeWakeProvider::new(vec![
        Err(AdapterError::Unavailable("initial".into())),
        Ok(vec![Wake::Signal, Wake::Timeout, Wake::Disconnected]),
        Ok(vec![Wake::Timeout]),
    ]));
    let mut retrying = RetryingPublicationListener::with_provider(fake_wake);
    assert!(!retrying.wait(0.0)); // subscribe error -> sleep 0 -> false
    assert!(retrying.wait(0.05)); // subscribe ok + Signal
    assert!(!retrying.wait(0.0)); // Timeout
    assert!(!retrying.wait(0.1)); // Disconnected -> resets inner + sleeps 0.1
}
