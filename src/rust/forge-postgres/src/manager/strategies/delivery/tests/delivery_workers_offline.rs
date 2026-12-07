//! Offline ScriptedSessionProvider tests for PgDeliveryWorkers.

use super::*;
use crate::boot::memory::{
    test_pg_config, FixtureRow, ScriptedError, ScriptedReply, ScriptedSessionProvider,
};
use serde_json::json;

fn pm_job(with_attempt: bool) -> Value {
    let id = Uuid::new_v4().to_string();
    let token = Uuid::new_v4().to_string();
    let attempt = if with_attempt {
        Value::String(Uuid::new_v4().to_string())
    } else {
        Value::Null
    };
    json!({
        "post_merge_id": id,
        "generation": 1,
        "lease_token": token,
        "verification_attempt_id": attempt,
        "project_alias": "homelab",
        "repository": "homelab",
        "target_branch": "main",
        "target_commit": "a".repeat(40),
        "target_tree": "b".repeat(40),
        "expected_previous_commit": "c".repeat(40),
    })
}

#[test]
fn merge_store_port_covers_claim_renew_intent_finish_and_native_failure() {
    let sessions = ScriptedSessionProvider::new();
    let store =
        PgDeliveryWorkers::with_sessions(sessions.session_factory(&test_pg_config("codex")));

    let merge_id = Uuid::new_v4().to_string();
    let token = Uuid::new_v4().to_string();
    let wf_id = Uuid::new_v4().to_string();
    let job = json!({
        "merge_id": merge_id,
        "lease_token": token,
        "project_alias": "homelab",
        "workflow_id": wf_id,
    });

    assert!(store.merge_claim("bad worker!").is_err());
    sessions.on_sql("merge_claim_v2", ScriptedReply::json_col(job.clone()));
    assert_eq!(store.merge_claim("w1").unwrap(), Some(job.clone()));

    sessions.on_sql(
        "merge_renew",
        ScriptedReply::single_row(FixtureRow::new().bool("r", true)),
    );
    assert!(store.merge_renew(&job).unwrap());

    assert!(store.merge_intent(&job, &json!("bad")).is_err());
    sessions.on_sql(
        "merge_intent",
        ScriptedReply::json_col(json!({"intent": 1})),
    );
    assert_eq!(
        store.merge_intent(&job, &json!({"ok": true})).unwrap(),
        json!({"intent": 1})
    );
    sessions.on_sql("merge_intent", ScriptedReply::empty_row());
    assert!(store.merge_intent(&job, &json!({"ok": true})).is_err());

    sessions.on_sql(
        "merge_observed_base",
        ScriptedReply::single_row(FixtureRow::new().bool("b", true)),
    );
    assert!(store.merge_observed_base(&job, &"a".repeat(40)).unwrap());

    // merge_finish + resolve_open_native_retries (both present=true and present=false)
    assert!(store.merge_finish(&job, "bogus", &json!({})).is_err());
    assert!(store.merge_finish(&job, "merged", &json!(null)).is_err());
    sessions.on_sql(
        "merge_finish",
        ScriptedReply::json_col(json!({"status": "merged"})),
    );
    sessions.on_sql(
        "SELECT forge_coding_reconciler_api.retry_event_resolve_open_scope",
        ScriptedReply::single_row(FixtureRow::new().i32("c", 2)),
    );
    sessions.on_sql(
        "SELECT to_regprocedure",
        ScriptedReply::Rows(vec![FixtureRow::new().bool("present", true)]),
    );
    assert_eq!(
        store
            .merge_finish(&job, "merged", &json!({"sha": "1"}))
            .unwrap(),
        json!({"status": "merged"})
    );

    // Conflict error maps to OutcomeConflictError
    sessions.on_sql(
        "merge_finish",
        ScriptedReply::Error(ScriptedError::OutcomeConflict("conflict".into())),
    );
    assert!(store.merge_finish(&job, "handoff", &json!({})).is_err());

    // native_merge_failure validation + handoff + Conflict + Connection errors
    assert!(store.native_merge_failure(&job, &json!(123)).is_err());
    let outcome = json!({"status": "handoff", "findings": []});
    sessions.on_sql(
        "native_merge_failure",
        ScriptedReply::json_col(json!({"status": "handoff", "workflow_id": wf_id})),
    );
    sessions.on_sql(
        "to_regprocedure",
        ScriptedReply::Rows(vec![FixtureRow::new().bool("present", false)]),
    );
    assert_eq!(
        store.native_merge_failure(&job, &outcome).unwrap()["status"],
        "handoff"
    );

    sessions.on_sql(
        "native_merge_failure",
        ScriptedReply::Error(ScriptedError::OutcomeConflict("dup".into())),
    );
    assert!(matches!(
        store.native_merge_failure(&job, &outcome),
        Err(NativeMergeFailureError::Conflict)
    ));

    sessions.on_sql(
        "native_merge_failure",
        ScriptedReply::Error(ScriptedError::Unavailable("gone".into())),
    );
    assert!(matches!(
        store.native_merge_failure(&job, &outcome),
        Err(NativeMergeFailureError::Connection(_))
    ));
}

#[test]
fn delivery_and_post_merge_ports_cover_claim_checkpoints_release_refs_and_evidence() {
    let sessions = ScriptedSessionProvider::new();
    let store =
        PgDeliveryWorkers::with_sessions(sessions.session_factory(&test_pg_config("codex")));

    // delivery_available owner mismatch vs true
    assert!(!store.delivery_available("other").unwrap());
    sessions.on_sql(
        "delivery_available",
        ScriptedReply::single_row(FixtureRow::new().bool("a", true)),
    );
    assert!(store.delivery_available("codex").unwrap());

    // claim_main_verification retry path vs legacy delivery vs legacy post_merge
    sessions.on_sql(
        "SELECT forge_coding_reconciler_api.main_verification_claim",
        ScriptedReply::json_col(json!({"id": 1})),
    );
    sessions.on_sql(
        "has_function_privilege",
        ScriptedReply::single_row(FixtureRow::new().bool("ok", true)),
    );
    assert_eq!(store.delivery_claim("w1").unwrap(), Some(json!({"id": 1})));

    sessions.on_sql(
        "has_function_privilege",
        ScriptedReply::single_row(FixtureRow::new().bool("ok", false)),
    );
    sessions.on_sql(
        "delivery_claim",
        ScriptedReply::json_col(json!({"legacy": 1})),
    );
    assert_eq!(
        store.delivery_claim("w1").unwrap(),
        Some(json!({"legacy": 1}))
    );
    sessions.on_sql(
        "post_merge_claim",
        ScriptedReply::json_col(json!({"legacy_pm": 1})),
    );
    assert_eq!(
        store.post_merge_claim("w1").unwrap(),
        Some(json!({"legacy_pm": 1}))
    );

    // Checkpoints + finish for both legacy and attempt paths
    for with_attempt in [false, true] {
        let job = pm_job(with_attempt);
        let action = verification_action_id(&job).unwrap();
        let prepare = Uuid::new_v5(&action, b"prepare-v1").to_string();
        let req = json!({
            "action_id": action.to_string(),
            "prepare_action_id": prepare,
        });
        sessions.on_sql(
            "forge_coding_reconciler_api.",
            ScriptedReply::single_row(FixtureRow::new().bool("b", true)),
        );
        assert!(store.delivery_renew(&job).unwrap());
        assert!(store.delivery_start_allowed(&job).unwrap());
        assert!(store.delivery_checkpoint(&job, &req).unwrap());
        assert!(store
            .delivery_finish(&job, "passed", &json!({}), "ok")
            .unwrap());
        assert!(store.delivery_retry_verification(&job, &json!({})).unwrap());
        assert!(store.post_merge_renew(&job).unwrap());
        assert!(store.post_merge_start_allowed(&job).unwrap());
        assert!(store.post_merge_checkpoint(&job, &req).unwrap());
        assert!(store.post_merge_retry(&job, &json!({})).unwrap());
        assert!(store
            .post_merge_finish(&job, "passed", &json!({}), "ok")
            .unwrap());

        assert!(store
            .delivery_checkpoint(&job, &json!({"action_id": "wrong"}))
            .is_err());
    }

    let job = pm_job(true);
    assert!(store
        .post_merge_finish(&job, "bad", &json!({}), "ok")
        .is_err());
    assert!(store
        .post_merge_finish(&job, "passed", &json!({}), &"x".repeat(4097))
        .is_err());

    // delivery_project_head, delivery_observe, record_release_candidate, observe_release_head, release refs
    sessions.on_sql(
        "delivery_project_head",
        ScriptedReply::json_col(json!({"head": "a"})),
    );
    assert!(store.delivery_project_head("homelab").unwrap().is_some());

    sessions.on_sql(
        "observe_release_work",
        ScriptedReply::json_col(json!({"obs": 1})),
    );
    assert!(store
        .delivery_observe(
            "homelab",
            "homelab",
            &"a".repeat(40),
            &"b".repeat(40),
            Some(&"c".repeat(40))
        )
        .is_ok());

    let obs = forge_work::publication::delivery_stores::ObservedReleaseCandidate {
        project: "homelab",
        repository: "homelab",
        verification: Uuid::new_v4(),
        commit: &"a".repeat(40),
        tree: &"b".repeat(40),
        release_baseline: Some("c"),
    };
    assert!(store.record_release_candidate(obs).unwrap());
    assert!(store
        .observe_release_head("homelab", "homelab", &"a".repeat(40), true)
        .unwrap());

    let target = json!({
        "commit": "a".repeat(40),
        "tree": "b".repeat(40),
    });
    sessions.on_sql("next_release_ref", ScriptedReply::json_col(target));
    assert!(store
        .next_release_ref("homelab", "homelab")
        .unwrap()
        .is_some());

    let token_uuid = Uuid::new_v4();
    let attempt = ReleaseRefAttempt {
        project: "homelab",
        repository: "homelab",
        commit: &"a".repeat(40),
        tree: &"b".repeat(40),
        previous: None,
        token: token_uuid,
    };
    assert!(store.claim_release_ref(&attempt).unwrap());
    assert!(store
        .finish_release_ref(&attempt, None, ReleaseRefOutcome::Accepted)
        .unwrap());

    let rel_job = json!({
        "release_id": Uuid::new_v4().to_string(),
        "generation": 1,
        "lease_token": Uuid::new_v4().to_string(),
    });
    sessions.on_sql(
        "delivery_release_claim",
        ScriptedReply::json_col(rel_job.clone()),
    );
    assert!(store.delivery_release_claim("w1").unwrap().is_some());
    assert!(store.delivery_release_renew(&rel_job).unwrap());
    assert!(store.delivery_release_start_allowed(&rel_job).unwrap());
    assert!(store
        .delivery_release_checkpoint(&rel_job, &json!({}))
        .unwrap());
    assert!(store
        .delivery_release_finish(&rel_job, "published", &json!({}), "done")
        .unwrap());

    // post_merge_available + stage evidence
    assert!(!store.post_merge_available("other").unwrap());
    sessions.on_sql(
        "post_merge_available",
        ScriptedReply::single_row(FixtureRow::new().bool("ok", true)),
    );
    sessions.on_sql(
        "SELECT to_regprocedure",
        ScriptedReply::Rows(vec![FixtureRow::new().bool("present", true)]),
    );
    assert!(store.post_merge_available("codex").unwrap());

    sessions.on_sql(
        "record_jenkins_stage_evidence",
        ScriptedReply::json_col(json!({"recorded": true})),
    );
    let mut mut_store =
        PgDeliveryWorkers::with_sessions(sessions.session_factory(&test_pg_config("codex")));
    assert!(mut_store
        .record_stage_evidence(&json!({"stage": "ci"}), &[json!({"chunk": 0})])
        .is_ok());
    assert!(mut_store.record_stage_evidence(&json!(1), &[]).is_err());
}
