//! Offline ScriptedSessionProvider tests for PgCiEventStore, ci_observations,
//! jetstream_outbox (PgOutbox, PgDeliveryAlerts), and branch (ReconcilerApi branch methods).

use super::*;
use crate::boot::memory::{
    test_pg_config, FixtureRow, ScriptedError, ScriptedReply, ScriptedSessionProvider,
};
use chrono::Utc;
use forge_core::io_client::IoClient;
use forge_ci_common::config::{JenkinsConfig, JenkinsConsumerConfig, JenkinsInstanceConfig};
use forge_ci_common::events::{JenkinsEventEmitParams, JenkinsEventKind};
use forge_work::event_delivery::max_delivery::{DeliveryDiagnostic, MaxDelivery};
use forge_work::event_delivery::{DeliveryKind, OutboxRequest, OutboxResponse, PublishReceipt};
use std::collections::{BTreeMap, BTreeSet};

fn jenkins_config() -> JenkinsConfig {
    let mut allowed_projects = BTreeSet::new();
    allowed_projects.insert("homelab".to_string());
    let mut allowed_instances = BTreeMap::new();
    allowed_instances.insert(
        "primary".to_string(),
        JenkinsInstanceConfig::new("primary", "https://ci.invalid", None).unwrap(),
    );
    let mut allowed_jobs = BTreeMap::new();
    let mut jobs = BTreeSet::new();
    jobs.insert("homelab-ci".to_string());
    allowed_jobs.insert("homelab".to_string(), jobs);
    let consumers = vec![JenkinsConsumerConfig::new(
        "delivery",
        "release",
        vec!["homelab".to_string()],
        vec![JenkinsEventKind::BuildCompleted],
        3,
        true,
    )
    .unwrap()];
    JenkinsConfig::new(
        "codex",
        allowed_projects,
        allowed_instances,
        allowed_jobs,
        consumers,
        10,
        60,
        10,
        5,
        5,
        60,
    )
    .unwrap()
}

fn sample_emit() -> JenkinsEventEmit {
    JenkinsEventEmit::create(JenkinsEventEmitParams {
        project_alias: "homelab".into(),
        jenkins_instance: "primary".into(),
        job_name: "homelab-ci".into(),
        delivery_id: "key-1".into(),
        event_kind: "build_completed".into(),
        occurred_at: "2026-12-05T12:00:00Z".into(),
        summary: "green".into(),
        build_number: Some(42),
        queue_id: Some(7),
        commit_sha: Some("a".repeat(40)),
        branch: Some("main".into()),
        build_result: Some("success".into()),
        stage_name: None,
        stage_status: None,
        duration_ms: Some(1200),
        started_at: None,
        action_id: Some(Uuid::new_v4().to_string()),
        build_url: Some("https://ci.invalid/job/homelab-ci/42/".into()),
        correlation_id: None,
        actor: None,
        backfilled: false,
        reconciled: false,
        completion_time_estimated: false,
        branch_scope: None,
    })
    .unwrap()
}

#[test]
fn pg_ci_event_store_emit_dedup_list_get_claim_complete_and_fail() {
    let sessions = ScriptedSessionProvider::new();
    let mut store = PgCiEventStore::with_sessions(
        jenkins_config(),
        sessions.session_factory(&test_pg_config("codex")),
    );
    assert_eq!(store.owner(), "codex");

    // Admission checks
    let mut bad_proj = sample_emit();
    bad_proj.project_alias = "unknown".into();
    assert!(store.emit(&bad_proj).is_err());

    let mut bad_url = sample_emit();
    bad_url.build_url = Some("https://evil.example/job/1".into());
    assert!(store.emit(&bad_url).is_err());

    // Fresh emit -> sequence + insert + enqueue + notify
    let emit = sample_emit();
    let event_id = Uuid::new_v4().to_string();
    sessions.on_sql(
        "FROM forge_agent.jenkins_events",
        ScriptedReply::Rows(vec![]),
    );
    sessions.on_sql(
        "SELECT count(*) AS pending_count",
        ScriptedReply::Rows(vec![FixtureRow::new().i64("pending_count", 0)]),
    );
    sessions.on_sql(
        "SELECT count(*) AS count",
        ScriptedReply::Rows(vec![FixtureRow::new().i64("count", 1)]),
    );
    sessions.on_sql(
        "COALESCE(MAX(sequence), 0)",
        ScriptedReply::Rows(vec![FixtureRow::new().i64("next_sequence", 1)]),
    );
    sessions.on_sql(
        "INSERT INTO forge_agent.jenkins_events",
        ScriptedReply::Rows(vec![FixtureRow::new()
            .text("event_id", &event_id)
            .text("project_alias", "homelab")
            .i64("sequence", 1)
            .text("payload_sha256", emit.payload_sha256())]),
    );
    sessions.on_sql(
        "INSERT INTO forge_agent.jenkins_event_deliveries",
        ScriptedReply::Affected(1),
    );
    let emitted = store.emit(&emit).unwrap();
    assert_eq!(emitted["deduplicated"], false);
    assert_eq!(emitted["deliveries_queued"], 1);

    // Deduplicated emit
    let stored_event_json = json!({
        "event_id": event_id,
        "owner_id": "codex",
        "project_alias": "homelab",
        "sequence": 1,
        "jenkins_instance": "primary",
        "job_name": "homelab-ci",
        "event_kind": "build_completed",
        "delivery_id": "key-1",
        "payload_sha256": emit.payload_sha256(),
        "build_number": 42,
        "queue_id": 7,
        "commit_sha": "a".repeat(40),
        "branch": "main",
        "build_result": "success",
        "stage_name": null,
        "stage_status": null,
        "duration_ms": 1200,
        "started_at": null,
        "action_id": emit.action_id,
        "build_url": "https://ci.invalid/job/homelab-ci/42/",
        "summary": "green",
        "correlation_id": null,
        "actor": null,
        "backfilled": false,
        "reconciled": false,
        "completion_time_estimated": false,
        "branch_scope": null,
        "occurred_at": "2026-12-05T12:00:00Z",
        "received_at": "2026-12-05T12:00:01Z",
    });
    sessions.on_sql(
        "FROM forge_agent.jenkins_events",
        ScriptedReply::Rows(vec![FixtureRow::new().json("j", stored_event_json.clone())]),
    );
    sessions.on_sql(
        "SELECT count(*) AS count",
        ScriptedReply::Rows(vec![FixtureRow::new().i64("count", 1)]),
    );
    let dedup = store.emit(&emit).unwrap();
    assert_eq!(dedup["deduplicated"], true);

    // List events & get event
    sessions.on_sql(
        "FROM forge_agent.jenkins_events e",
        ScriptedReply::Rows(vec![FixtureRow::new().json("j", stored_event_json.clone())]),
    );
    let listed = store
        .list_events(
            "homelab",
            0,
            10,
            Some("homelab-ci"),
            Some(JenkinsEventKind::BuildCompleted),
            Some(&"a".repeat(40)),
        )
        .unwrap();
    assert_eq!(listed["events"].as_array().unwrap().len(), 1);

    let delivery_id = Uuid::new_v4().to_string();
    let lease_token = Uuid::new_v4().to_string();
    let delivery_json = json!({
        "delivery_row_id": delivery_id,
        "owner_id": "codex",
        "event_id": event_id,
        "project_alias": "homelab",
        "event_sequence": 1,
        "consumer_name": "delivery",
        "status": "leased",
        "attempt_count": 1,
        "max_attempts": 3,
        "worker_id": "w1",
        "lease_token": lease_token,
        "lease_expires_at": "2026-12-05T12:05:00Z",
        "next_attempt_at": "2026-12-05T12:00:00Z",
        "last_error": null,
        "receipt_digest": null,
        "consumed_at": null,
        "created_at": "2026-12-05T12:00:00Z",
        "updated_at": "2026-12-05T12:00:00Z",
    });
    sessions.on_sql(
        "FROM forge_agent.jenkins_event_deliveries d",
        ScriptedReply::Rows(vec![FixtureRow::new().json("j", delivery_json.clone())]),
    );
    let got = store.get_event("homelab", &event_id).unwrap();
    assert_eq!(got["deliveries"].as_array().unwrap().len(), 1);

    let list_deliv = store
        .list_deliveries(
            "homelab",
            Some("delivery"),
            Some("leased"),
            1,
            Some("a"),
            10,
        )
        .unwrap();
    assert_eq!(list_deliv["deliveries"].as_array().unwrap().len(), 1);

    // Claim next
    let row_uuid = Uuid::parse_str(&delivery_id).unwrap();
    sessions.on_sql("WITH exhausted AS", ScriptedReply::Affected(0));
    sessions.on_sql(
        "SELECT d.delivery_row_id AS row_id",
        ScriptedReply::Rows(vec![FixtureRow::new().uuid("row_id", row_uuid)]),
    );
    sessions.on_sql(
        "UPDATE forge_agent.jenkins_event_deliveries",
        ScriptedReply::Affected(1),
    );
    sessions.on_sql(
        "WHERE delivery_row_id = $1",
        ScriptedReply::Rows(vec![FixtureRow::new().json("j", delivery_json)]),
    );
    sessions.on_sql(
        "WHERE owner_id = $1 AND event_id = $2",
        ScriptedReply::Rows(vec![FixtureRow::new().json("j", stored_event_json.clone())]),
    );
    let claimed = store
        .claim_next(&["delivery".into()], "w1", Some(30))
        .unwrap();
    assert!(claimed.is_some());

    // renew_lease, complete_delivery, fail_delivery (retryable & dead-letter)
    sessions.on_sql(
        "RETURNING delivery_row_id",
        ScriptedReply::Rows(vec![FixtureRow::new().uuid("delivery_row_id", row_uuid)]),
    );
    assert!(store
        .renew_lease(&delivery_id, &lease_token, Some(60))
        .unwrap());
    assert!(store
        .complete_delivery(&delivery_id, &lease_token, &"b".repeat(64))
        .unwrap());

    sessions.on_sql(
        "SELECT attempt_count, max_attempts",
        ScriptedReply::Rows(vec![FixtureRow::new()
            .i32("attempt_count", 1)
            .i32("max_attempts", 3)]),
    );
    assert_eq!(
        store
            .fail_delivery(
                &delivery_id,
                &lease_token,
                "transient",
                true,
                Some(5),
                Some(60)
            )
            .unwrap()
            .as_deref(),
        Some("failed")
    );
    assert_eq!(
        store
            .fail_delivery(&delivery_id, &lease_token, "fatal", false, None, None)
            .unwrap()
            .as_deref(),
        Some("dead_lettered")
    );

    // Observations upsert & get
    let event_rec = forge_ci_common::store::row_to_event(&stored_event_json).unwrap();
    sessions.on_sql(
        "INSERT INTO forge_agent.jenkins_observations",
        ScriptedReply::Rows(vec![FixtureRow::new().bool("ok", true)]),
    );
    assert_eq!(
        store.upsert_observation(&event_rec).unwrap()["applied"],
        true
    );
    sessions.on_sql(
        "FROM forge_agent.jenkins_observations",
        ScriptedReply::Rows(vec![FixtureRow::new().json("j", stored_event_json)]),
    );
    assert!(store
        .get_observation(
            "homelab",
            "primary",
            "homelab-ci",
            &event_rec.observation_key()
        )
        .unwrap()
        .is_some());
}

#[test]
fn pg_outbox_alerts_and_agent_branch_dao_work_offline() {
    let sessions = ScriptedSessionProvider::new();
    let cfg = test_pg_config("codex");

    // 1. PgOutbox (standard + workspace_wakeups) & PgDeliveryAlerts
    let outbox =
        crate::dao::jetstream_outbox::PgOutbox::with_sessions(sessions.session_factory(&cfg));
    sessions.on_sql(
        "prune_confirmed",
        ScriptedReply::single_row(FixtureRow::new().i32("n", 3)),
    );
    assert_eq!(
        outbox
            .execute(OutboxRequest::PruneConfirmed { limit: 10 })
            .unwrap(),
        OutboxResponse::Pruned(3)
    );
    assert!(outbox
        .execute(OutboxRequest::PruneConfirmed { limit: 0 })
        .is_err());

    let ev_id = Uuid::new_v4();
    let task_id = Uuid::new_v4();
    sessions.on_sql(
        "forge_event_relay_api.pending($1,$2)",
        ScriptedReply::Rows(vec![FixtureRow::new()
            .uuid("event_id", ev_id)
            .uuid("task_id", task_id)
            .text("profile", "codex")
            .null("release_version", tokio_postgres::types::Type::TEXT)
            .null("release_roles", tokio_postgres::types::Type::TEXT_ARRAY)]),
    );
    match outbox.execute(OutboxRequest::Pending { limit: 5 }).unwrap() {
        OutboxResponse::Pending(items) => assert_eq!(items.len(), 1),
        other => panic!("unexpected: {other:?}"),
    }

    sessions.on_sql(
        "forge_event_relay_api.confirm",
        ScriptedReply::single_row(FixtureRow::new().bool("c", true)),
    );
    assert_eq!(
        outbox
            .execute(OutboxRequest::Confirm {
                event_id: ev_id,
                receipt: PublishReceipt {
                    stream: "forge-events".into(),
                    sequence: 1,
                },
            })
            .unwrap(),
        OutboxResponse::Confirmed
    );

    // PgDeliveryAlerts
    let alerts = crate::dao::jetstream_outbox::PgDeliveryAlerts(
        crate::dao::jetstream_outbox::PgOutbox::with_sessions(sessions.session_factory(&cfg)),
    );
    sessions.on_sql(
        "delivery_alerts_ready",
        ScriptedReply::single_row(FixtureRow::new().bool("r", true)),
    );
    assert!(alerts.check_ready().is_ok());
    sessions.on_sql(
        "record_max_delivery",
        ScriptedReply::single_row(FixtureRow::new().bool("r", true)),
    );
    assert!(alerts
        .execute(DeliveryDiagnostic {
            advisory: MaxDelivery {
                advisory_id: "adv-1".into(),
                pool: "tasks".into(),
                sequence: 1,
                deliveries: 5,
            },
            event: Some(ev_id),
        })
        .is_ok());

    // Workspace wakeups mode
    let ws_outbox =
        crate::dao::jetstream_outbox::PgOutbox::with_sessions(sessions.session_factory(&cfg))
            .workspace_wakeups();
    assert!(ws_outbox
        .execute(OutboxRequest::PruneConfirmed { limit: 5 })
        .is_err());
    sessions.on_sql(
        "pending_workspace",
        ScriptedReply::Rows(vec![FixtureRow::new()
            .uuid("event_id", ev_id)
            .text("project_alias", "homelab")]),
    );
    if let OutboxResponse::Pending(items) = ws_outbox
        .execute(OutboxRequest::Pending { limit: 5 })
        .unwrap()
    {
        assert_eq!(
            items[0].kind,
            DeliveryKind::WorkspaceWake {
                project: "homelab".into(),
            }
        );
    }

    // 2. ReconcilerApi agent_branch DAO methods
    let branch_doc = json!({
        "owner_id": "codex",
        "project_alias": "homelab",
        "agent_profile": "codex",
        "branch_name": "feature/codex",
        "branch_scope": "profile",
        "head_commit_sha": "a".repeat(40),
        "fetched_main_sha": "b".repeat(40),
        "fetched_main_at": "2026-12-05T12:00:00Z",
        "sync_status": "synced",
        "conflict_paths": ["a.rs"],
        "cache_status": "warm",
        "cache_updated_at": null,
        "last_task_id": task_id.to_string(),
        "last_correlation_id": null,
        "updated_at": "2026-12-05T12:00:00Z",
        "reservation_status": "reserved",
        "active_scope_kind": "task",
        "active_scope_id": task_id.to_string(),
        "active_root_task_id": task_id.to_string(),
        "active_task_id": task_id.to_string(),
        "active_review_id": null,
        "active_publication_id": null,
        "active_candidate_commit": null,
        "active_pr_url": null,
        "reservation_epoch": 2,
        "reserved_at": "2026-12-05T12:00:00Z",
        "released_at": null,
        "release_reason": null,
        "reservation_blocker": null,
    });
    let mut api = crate::reconciler::ReconcilerApi::new(sessions.database_session(&cfg));
    sessions.on_sql(
        "forge_coding_reconciler_api.agent_branch_",
        ScriptedReply::json_col(branch_doc),
    );
    assert!(api.agent_branch_get("homelab", "codex").unwrap().is_some());
    assert!(api
        .agent_branch_upsert(
            "homelab",
            "codex",
            "feature/codex",
            "profile",
            &Default::default()
        )
        .is_ok());
    assert!(api
        .agent_branch_acquire(
            "homelab",
            "codex",
            "feature/codex",
            "profile",
            "task",
            task_id,
            task_id,
            task_id,
            None,
            None
        )
        .is_ok());
    assert!(api
        .agent_branch_verify_owner("homelab", "codex", "task", task_id, 2)
        .is_ok());
    assert!(api
        .agent_branch_record_publication("homelab", "codex", "task", task_id, 2, None, None, None)
        .is_ok());
    assert!(api
        .agent_branch_set_blocker("homelab", "codex", "task", task_id, 2, "open_pr")
        .is_ok());
    assert!(api
        .agent_branch_release("homelab", "codex", "task", task_id, 2, "done", true, None)
        .is_ok());

    sessions.on_sql(
        "agent_branch_reconcilable_reservations",
        ScriptedReply::json_col(json!([{"branch": "feature/codex"}])),
    );
    assert_eq!(
        api.agent_branch_reconcilable_reservations(10)
            .unwrap()
            .len(),
        1
    );
    assert!(api.agent_branch_reconcilable_reservations(0).is_err());

    sessions.on_sql(
        "task_branch_scope",
        ScriptedReply::json_col(json!({"s": 1})),
    );
    assert!(api.task_branch_scope("homelab", task_id).unwrap().is_some());

    let _ = (Utc::now(), ScriptedError::ResultMismatch("rm".into()));
}
