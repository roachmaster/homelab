//! Offline ScriptedSessionProvider tests for PgExternalDeliveryStore and PgBranchProvider.

use super::*;
use crate::boot::memory::{
    test_pg_config, FixtureRow, ScriptedError, ScriptedReply, ScriptedSessionProvider,
};
use serde_json::json;

fn sample_lease(kind: &str) -> ExternalDeliveryLease {
    ExternalDeliveryLease {
        action_id: Uuid::new_v4().to_string(),
        workflow_id: Uuid::new_v4().to_string(),
        project_alias: "homelab".to_string(),
        generation: 2,
        token: Uuid::new_v4().to_string(),
        kind: kind.to_string(),
        lease_until: "2026-12-05T13:00:00Z".to_string(),
        request: json!({"project_alias": "homelab"}),
    }
}

#[test]
fn external_delivery_store_factory_and_scope_validation() {
    let sessions = ScriptedSessionProvider::new();
    let factory_cfg = sessions.session_factory(&test_pg_config("codex"));
    assert!(PgExternalDeliveryStore::with_sessions(factory_cfg.clone(), "   ").is_err());
    assert!(PgExternalDeliveryStoreFactory::with_sessions(factory_cfg.clone(), "").is_err());

    let factory = PgExternalDeliveryStoreFactory::with_sessions(factory_cfg, "codex").unwrap();
    let mut store = factory.create();

    sessions.fail_acquire(ScriptedError::AccessDenied("stale lease".into()));
    let err = store.claim("worker-1").unwrap_err();
    assert!(matches!(err, DeliveryStoreError::Rejected(409, _)));

    sessions.clear_acquire_error();
    sessions.fail_acquire(ScriptedError::Unavailable("down".into()));
    let err = store.claim("worker-1").unwrap_err();
    assert!(matches!(err, DeliveryStoreError::Store(_)));
}

#[test]
fn external_delivery_claim_renew_and_checkpoint_paths() {
    let sessions = ScriptedSessionProvider::new();
    let mut store = PgExternalDeliveryStore::with_sessions(
        sessions.session_factory(&test_pg_config("codex")),
        "codex",
    )
    .unwrap();

    let lease = sample_lease("external_merge");
    let lease_doc = json!({
        "action_id": lease.action_id,
        "workflow_id": lease.workflow_id,
        "project_alias": lease.project_alias,
        "generation": 2,
        "token": lease.token,
        "kind": "external_merge",
        "lease_until": lease.lease_until,
        "request": {"project_alias": "homelab"}
    });
    sessions.on_sql(
        "external_delivery_claim_v3",
        ScriptedReply::json_col(lease_doc),
    );
    let claimed = store.claim("worker-1").unwrap().unwrap();
    assert_eq!(claimed.action_id, lease.action_id);

    // Malformed lease document returns Store error
    sessions.on_sql(
        "external_delivery_claim_v3",
        ScriptedReply::json_col(json!({"bad": true})),
    );
    assert!(store.claim("worker-1").is_err());

    // Empty claim returns None
    sessions.on_sql("external_delivery_claim_v3", ScriptedReply::empty_row());
    assert!(store.claim("worker-1").unwrap().is_none());

    // Renew normal vs expired_merge_observation
    sessions.on_sql(
        "forge_external_workflow_delivery_api.renew",
        ScriptedReply::json_col(json!(true)),
    );
    assert_eq!(store.renew(&lease).unwrap(), json!(true));

    let obs_lease = sample_lease("expired_merge_observation");
    sessions.on_sql(
        "external_observation_renew",
        ScriptedReply::json_col(json!(false)),
    );
    assert_eq!(store.renew(&obs_lease).unwrap(), json!(false));

    // P0009 maps to stale_delivery_lease 409
    sessions.on_sql(
        "external_observation_renew",
        ScriptedReply::Error(ScriptedError::constraint("P0009", "stale")),
    );
    assert!(matches!(
        store.renew(&obs_lease),
        Err(DeliveryStoreError::Rejected(409, _))
    ));

    // Checkpoint happy & recovery cases + unconfirmed rejection
    let submitted = json!({"status": "merged", "receipt": {"ok": true}});
    sessions.on_sql(
        "forge_external_workflow_delivery_api.checkpoint",
        ScriptedReply::json_col(submitted.clone()),
    );
    assert_eq!(store.checkpoint(&lease, &submitted).unwrap(), submitted);

    // Mismatch without expired_merge_observation fails
    sessions.on_sql(
        "forge_external_workflow_delivery_api.checkpoint",
        ScriptedReply::json_col(json!({"status": "failed", "receipt": {"ok": false}})),
    );
    assert!(store.checkpoint(&lease, &submitted).is_err());

    // expired_merge_observation special recovery: main_changed vs pending with same receipt
    let main_changed = json!({"status": "main_changed", "receipt": {"head": "abc"}});
    sessions.on_sql(
        "external_observation_checkpoint",
        ScriptedReply::json_col(json!({"status": "pending", "receipt": {"head": "abc"}})),
    );
    assert!(store.checkpoint(&obs_lease, &main_changed).is_ok());

    // expired_merge_observation matching merge commit/tree/expected_main
    let sha1 = "a".repeat(40);
    let sha2 = "b".repeat(40);
    let sha3 = "c".repeat(40);
    let merge_sub = json!({
        "status": "merged",
        "receipt": {
            "merge_commit": sha1,
            "candidate_tree": sha2,
            "expected_main": sha3,
            "extra": 1
        }
    });
    sessions.on_sql(
        "external_observation_checkpoint",
        ScriptedReply::json_col(json!({
            "status": "merged",
            "receipt": {
                "merge_commit": sha1,
                "candidate_tree": sha2,
                "expected_main": sha3,
                "extra": 2
            }
        })),
    );
    assert!(store.checkpoint(&obs_lease, &merge_sub).is_ok());

    // Caller omits receipt -> accepted if saved.receipt non-null
    sessions.on_sql(
        "forge_external_workflow_delivery_api.checkpoint",
        ScriptedReply::json_col(json!({"status": "merged", "receipt": {"id": 1}})),
    );
    assert!(store
        .checkpoint(&lease, &json!({"status": "merged"}))
        .is_ok());

    // Saved receipt is null -> rejected
    sessions.on_sql(
        "forge_external_workflow_delivery_api.checkpoint",
        ScriptedReply::json_col(json!({"status": "merged", "receipt": null})),
    );
    assert!(store
        .checkpoint(&lease, &json!({"status": "merged"}))
        .is_err());

    // Bad lease generation/UUID validation
    let mut bad_lease = lease.clone();
    bad_lease.generation = 0;
    assert!(store.renew(&bad_lease).is_err());
    bad_lease.generation = 1;
    bad_lease.action_id = "not-uuid".into();
    assert!(store.renew(&bad_lease).is_err());
}

#[test]
fn external_delivery_store_agent_branch_operations() {
    let sessions = ScriptedSessionProvider::new();
    let mut store = PgExternalDeliveryStore::with_sessions(
        sessions.session_factory(&test_pg_config("codex")),
        "codex",
    )
    .unwrap();
    let wf = Uuid::new_v4().to_string();
    let root = Uuid::new_v4().to_string();
    let task = Uuid::new_v4().to_string();

    sessions.on_sql(
        "forge_external_delivery_api.agent_branch_",
        ScriptedReply::json_col(json!({"ok": true})),
    );
    assert_eq!(
        store
            .agent_branch_acquire(
                "homelab",
                "codex",
                "feature/codex",
                "profile",
                &wf,
                &root,
                &task
            )
            .unwrap(),
        json!({"ok": true})
    );
    assert_eq!(
        store
            .agent_branch_verify_owner("homelab", "codex", &wf, 3)
            .unwrap(),
        json!({"ok": true})
    );
    let upsert = BranchUpsert {
        head_commit_sha: Some("a".repeat(40)),
        fetched_main_sha: Some("b".repeat(40)),
        fetched_main_at: Some("2026-12-05T12:00:00Z".into()),
        sync_status: Some("synced".into()),
        conflict_paths: Some(vec!["src/lib.rs".into()]),
        cache_status: Some("warm".into()),
        last_task_id: Some(task.clone()),
        last_correlation_id: Some(root.clone()),
    };
    assert_eq!(
        store
            .agent_branch_upsert("homelab", "codex", "feature/codex", "profile", &upsert)
            .unwrap(),
        json!({"ok": true})
    );
    assert_eq!(
        store
            .agent_branch_release(
                "homelab",
                "codex",
                &wf,
                3,
                "merged",
                true,
                Some(&"a".repeat(40))
            )
            .unwrap(),
        json!({"ok": true})
    );

    // Invalid timestamp & null response error paths
    let bad_ts = BranchUpsert {
        fetched_main_at: Some("not-a-ts".into()),
        ..Default::default()
    };
    assert!(store
        .agent_branch_upsert("homelab", "codex", "feature/codex", "profile", &bad_ts)
        .is_err());

    sessions.on_sql(
        "forge_external_delivery_api.agent_branch_",
        ScriptedReply::empty_row(),
    );
    assert!(store
        .agent_branch_verify_owner("homelab", "codex", &wf, 3)
        .is_err());
}

#[test]
fn pg_branch_provider_covers_all_port_methods_and_validation() {
    let sessions = ScriptedSessionProvider::new();
    let cfg = test_pg_config("codex");
    let mut provider = PgBranchProvider::new(sessions.database_session(&cfg));

    let scope_id = Uuid::new_v4().to_string();
    let root_id = Uuid::new_v4().to_string();
    let task_id = Uuid::new_v4().to_string();
    let review_id = Uuid::new_v4().to_string();
    let pub_id = Uuid::new_v4().to_string();

    sessions.on_sql(
        "forge_coding_reconciler_api.task_branch_scope",
        ScriptedReply::json_col(json!({"branch": "feature/codex"})),
    );
    assert!(provider
        .task_branch_scope("homelab", &task_id)
        .unwrap()
        .is_some());
    assert!(provider.task_branch_scope("homelab", "BAD").is_err());

    sessions.on_sql(
        "forge_coding_reconciler_api.agent_branch_get",
        ScriptedReply::empty_row(),
    );
    assert!(provider
        .agent_branch_get("homelab", "codex")
        .unwrap()
        .is_none());

    sessions.on_sql(
        "forge_coding_reconciler_api.agent_branch_",
        ScriptedReply::json_col(json!({"epoch": 1})),
    );
    assert!(provider
        .agent_branch_acquire(
            "homelab",
            "codex",
            "feature/codex",
            "profile",
            "review",
            &scope_id,
            &root_id,
            &task_id,
            Some(&review_id),
            Some(&pub_id),
        )
        .is_ok());
    assert!(provider
        .agent_branch_verify_owner("homelab", "codex", "review", &scope_id, 1)
        .is_ok());
    assert!(provider
        .agent_branch_record_publication(
            "homelab",
            "codex",
            "review",
            &scope_id,
            1,
            Some(&"a".repeat(40)),
            Some("https://github.com/org/repo/pull/1"),
            Some(&pub_id),
        )
        .is_ok());
    assert!(provider
        .agent_branch_upsert(
            "homelab",
            "codex",
            "feature/codex",
            "profile",
            Some(&"a".repeat(40)),
            Some(&"b".repeat(40)),
            Some("2026-12-05T12:00:00Z"),
            Some("synced"),
            Some(vec!["a.rs".into()]),
            Some("warm"),
            Some(&task_id),
            Some(&root_id),
        )
        .is_ok());
    assert!(provider
        .agent_branch_set_blocker("homelab", "codex", "review", &scope_id, 1, Some("pr_open"))
        .is_ok());
    assert!(provider
        .agent_branch_release("homelab", "codex", "review", &scope_id, 1, "merged", true, None)
        .is_ok());

    // Invalid UUID casing triggers coerce_uuid rejection
    assert!(provider
        .agent_branch_verify_owner("homelab", "codex", "review", &scope_id.to_uppercase(), 1)
        .is_err());

    // Reconcilable reservations array, empty, and non-array error
    sessions.on_sql(
        "agent_branch_reconcilable_reservations",
        ScriptedReply::json_col(json!([{"id": 1}])),
    );
    assert_eq!(
        provider
            .agent_branch_reconcilable_reservations()
            .unwrap()
            .unwrap()
            .len(),
        1
    );
    sessions.on_sql(
        "agent_branch_reconcilable_reservations",
        ScriptedReply::empty_row(),
    );
    assert!(provider
        .agent_branch_reconcilable_reservations()
        .unwrap()
        .unwrap()
        .is_empty());
    sessions.on_sql(
        "agent_branch_reconcilable_reservations",
        ScriptedReply::json_col(json!({"not": "array"})),
    );
    assert!(provider.agent_branch_reconcilable_reservations().is_err());

    // Null document error path
    sessions.on_sql(
        "forge_coding_reconciler_api.agent_branch_set_blocker",
        ScriptedReply::empty_row(),
    );
    assert!(provider
        .agent_branch_set_blocker("homelab", "codex", "review", &scope_id, 1, None)
        .is_err());

    let _ = FixtureRow::new();
}
