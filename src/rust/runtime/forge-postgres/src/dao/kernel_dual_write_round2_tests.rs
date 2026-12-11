//! Offline regression tests for defect round 2 (Codex PR #149 confirmation residuals A, B, C, D).

use super::kernel_dual_write::{on_cancel, on_review_claim, on_worker_claim};
use super::kernel_dual_write_confirm_tests::{
    external_pinned_recipe, sample_external_claim, ArcStatefulProvider, FakeHead, StatefulHandle,
    StatefulKernelSql,
};
use super::worker::{ResultManifest, StopProof, WorkerApi};
use crate::boot::DatabaseSessionFactory;
use crate::config::PgConfig;
use crate::publication_store_adapter::PgPublicationStore;
use crate::review_store::PgReviewStore;
use crate::tx::Tx;
use crate::work_store::{PgWorkStore, ReviewPolicy};
use chrono::{DateTime, Duration, SecondsFormat, Utc};
use forge_core::provider::Factory;
use forge_work::publication::publication::PublicationClaimPort;
use forge_work::work_actors::{Actor, ActorKind};
use forge_work::work_config::parse_work_config;
use forge_work::work_requests::CancelRequest;
use forge_work::worker::review_ports::ReviewStorePort;
use serde_json::json;
use std::sync::Arc;
use uuid::Uuid;

fn work_store_with_catalog(
    state: Arc<StatefulKernelSql>,
    profiles: serde_json::Value,
) -> PgWorkStore {
    let cfg = parse_work_config(&json!({
        "owner": "leo",
        "allowed_projects": ["homelab"],
        "allowed_modes": ["plan", "review", "implement"],
        "profiles": profiles,
    }))
    .unwrap();
    PgWorkStore::new(
        state,
        "leo",
        vec!["homelab".into()],
        10,
        ReviewPolicy::agent_defaults(),
    )
    .with_recipe_catalog(&cfg)
    .unwrap()
    .with_kernel_dual_write(true)
}

#[test]
fn round2_item_a_first_insert_with_contrary_internal_alias_consults_pinned_recipe_and_classifies_external(
) {
    let state = Arc::new(StatefulKernelSql::default());
    let task_id = Uuid::new_v4();
    state
        .coding_task_recipes
        .lock()
        .unwrap()
        .insert(task_id, external_pinned_recipe());

    // Historically external alias `codex-author` is now configured as INTERNAL in today's catalog.
    let store = work_store_with_catalog(
        state.clone(),
        json!({
            "codex-author": {
                "backend": "codex",
                "model": "gpt-5",
                "resource_profile": "forge-coding-v10",
                "branch": "feature/codex"
            }
        }),
    );

    let req = CancelRequest {
        project_alias: "homelab".into(),
        task_id,
        expected_revision: 1,
        idempotency_key: "cancel-contrary-alias-first-insert".into(),
        actor: Actor {
            kind: ActorKind::Operator,
            id: "leo".into(),
        },
        cause: None,
    };
    {
        let mut h = StatefulHandle(&state);
        let mut tx = Tx::new(&mut h);
        on_cancel(
            &mut tx,
            &store,
            &req,
            "implement",
            "codex-author",
            "operator_request",
            Uuid::new_v4(),
        )
        .unwrap();
    }

    let heads = state.heads.lock().unwrap();
    let head = heads.get(&task_id).expect("seeded head must exist");
    assert_eq!(
        head.visibility_boundary, "external",
        "Item A: pre-Slice-2 task's own external pinned_recipe must not be overridden by a contrary internal catalog alias on first insert"
    );
}

#[test]
fn round2_item_a_control_touch_as_final_write_repairs_mis_seeded_head_despite_contrary_internal_alias(
) {
    let state = Arc::new(StatefulKernelSql::default());
    let task_id = Uuid::new_v4();
    let review_id = Uuid::new_v4();
    let ts = Utc::now();
    state
        .coding_task_recipes
        .lock()
        .unwrap()
        .insert(task_id, external_pinned_recipe());

    // Previously mis-seeded head (internal, seeded=true) plus child PeerReview head.
    state.heads.lock().unwrap().insert(
        task_id,
        FakeHead {
            correlation_id: task_id,
            parent_correlation_id: None,
            owner_id: "leo".into(),
            project_alias: "homelab".into(),
            lifecycle_kind: "coding_task".into(),
            visibility_boundary: "internal".into(),
            current_stage: "implement".into(),
            status: "queued".into(),
            assigned_queue: Some("coding.codex-author".into()),
            lease_holder: None,
            lease_token: None,
            lease_expires_at: None,
            version: 1,
            last_seq: 1,
            overview: json!({"seeded": true, "mode": "implement", "agent_profile": "codex-author"}),
            ts,
        },
    );
    state.heads.lock().unwrap().insert(
        review_id,
        FakeHead {
            correlation_id: review_id,
            parent_correlation_id: Some(task_id),
            owner_id: "leo".into(),
            project_alias: "homelab".into(),
            lifecycle_kind: "peer_review".into(),
            visibility_boundary: "internal".into(),
            current_stage: "local".into(),
            status: "queued".into(),
            assigned_queue: Some("review.verify".into()),
            lease_holder: None,
            lease_token: None,
            lease_expires_at: None,
            version: 1,
            last_seq: 1,
            overview: json!({"task_id": task_id.to_string(), "phase": "local"}),
            ts,
        },
    );

    // Today's catalog maps `codex-author` to INTERNAL settings.
    let store = work_store_with_catalog(
        state.clone(),
        json!({
            "codex-author": {
                "backend": "codex",
                "model": "gpt-5",
                "resource_profile": "forge-coding-v10",
                "branch": "feature/codex"
            }
        }),
    );

    // Cancel arrives as the final write — there is no later repair hook!
    let req = CancelRequest {
        project_alias: "homelab".into(),
        task_id,
        expected_revision: 1,
        idempotency_key: "cancel-final-write-repair".into(),
        actor: Actor {
            kind: ActorKind::Operator,
            id: "leo".into(),
        },
        cause: None,
    };
    {
        let mut h = StatefulHandle(&state);
        let mut tx = Tx::new(&mut h);
        on_cancel(
            &mut tx,
            &store,
            &req,
            "implement",
            "codex-author",
            "operator_request",
            Uuid::new_v4(),
        )
        .unwrap();
    }

    let heads = state.heads.lock().unwrap();
    assert_eq!(
        heads[&task_id].visibility_boundary, "external",
        "Item A: control touch as final write must repair mis-seeded head from its own pinned_recipe despite contrary internal catalog alias"
    );
    assert_eq!(
        heads[&review_id].visibility_boundary, "external",
        "Item A: promoting mis-seeded head on final control touch must also promote child PeerReview"
    );
    assert_eq!(heads[&task_id].status, "cancelled");
}

#[test]
fn round2_item_a_review_claim_first_touch_and_unpinned_task_classify_consistently() {
    let state = Arc::new(StatefulKernelSql::default());
    let hist_task_id = Uuid::new_v4();
    let review_id = Uuid::new_v4();
    let lease_token = Uuid::new_v4();
    state
        .coding_task_recipes
        .lock()
        .unwrap()
        .insert(hist_task_id, external_pinned_recipe());

    // 1. Native review_claim first touch classifies the historical task as external from its pin.
    let native_review_job = json!({
        "review_id": review_id.to_string(),
        "task_id": hist_task_id.to_string(),
        "attempt_id": Uuid::new_v4().to_string(),
        "project_alias": "homelab",
        "phase": "local",
        "lease_token": lease_token.to_string(),
        "status": "checking"
    });
    {
        let mut h = StatefulHandle(&state);
        let mut tx = Tx::new(&mut h);
        on_review_claim(
            &mut tx,
            true,
            "leo",
            "reconciler-1",
            &native_review_job,
            Utc::now() + Duration::seconds(60),
        )
        .unwrap();
    }
    assert_eq!(
        state.heads.lock().unwrap()[&hist_task_id].visibility_boundary,
        "external"
    );
    assert_eq!(
        state.heads.lock().unwrap()[&review_id].visibility_boundary,
        "external"
    );

    // 2. A genuinely new/unpinned task (no pinned_recipe row) still classifies from its catalog alias.
    let unpinned_ext_id = Uuid::new_v4();
    let unpinned_int_id = Uuid::new_v4();
    let store = work_store_with_catalog(
        state.clone(),
        json!({
            "codex-author": {
                "backend": "codex",
                "model": "gpt-5",
                "resource_profile": "forge-coding-v10",
                "branch": "feature/codex"
            },
            "muse-db-primary": {
                "backend": "muse",
                "model": "external-runner",
                "resource_profile": "forge-external-db-v2",
                "branch": "feature/muse",
                "execution_enabled": true
            }
        }),
    );
    for (tid, alias, key) in [
        (unpinned_ext_id, "muse-db-primary", "cancel-unpinned-ext"),
        (unpinned_int_id, "codex-author", "cancel-unpinned-int"),
    ] {
        let req = CancelRequest {
            project_alias: "homelab".into(),
            task_id: tid,
            expected_revision: 1,
            idempotency_key: key.into(),
            actor: Actor {
                kind: ActorKind::Operator,
                id: "leo".into(),
            },
            cause: None,
        };
        let mut h = StatefulHandle(&state);
        let mut tx = Tx::new(&mut h);
        on_cancel(
            &mut tx,
            &store,
            &req,
            "implement",
            alias,
            "operator_request",
            Uuid::new_v4(),
        )
        .unwrap();
    }
    let heads = state.heads.lock().unwrap();
    assert_eq!(heads[&unpinned_ext_id].visibility_boundary, "external");
    assert_eq!(heads[&unpinned_int_id].visibility_boundary, "internal");
}

fn internal_pinned_recipe() -> serde_json::Value {
    json!({
        "version": 2,
        "backend": "codex",
        "model": "gpt-5",
        "resource_profile": "forge-coding-v10",
        "mode": "implement"
    })
}

#[test]
fn round2_item_c_cancel_with_external_catalog_alias_never_promotes_historically_internal_head() {
    let state = Arc::new(StatefulKernelSql::default());
    let ts = Utc::now();

    // Today's catalog configures `muse-db-primary` as EXTERNAL.
    let store = work_store_with_catalog(
        state.clone(),
        json!({
            "muse-db-primary": {
                "backend": "muse",
                "model": "external-runner",
                "resource_profile": "forge-external-db-v2",
                "branch": "feature/muse",
                "execution_enabled": true
            }
        }),
    );

    // 1. Authoritatively submitted (non-seeded) internal head + internal pinned_recipe.
    let submitted_int_id = Uuid::new_v4();
    state
        .coding_task_recipes
        .lock()
        .unwrap()
        .insert(submitted_int_id, internal_pinned_recipe());
    state.heads.lock().unwrap().insert(
        submitted_int_id,
        FakeHead {
            correlation_id: submitted_int_id,
            parent_correlation_id: None,
            owner_id: "leo".into(),
            project_alias: "homelab".into(),
            lifecycle_kind: "coding_task".into(),
            visibility_boundary: "internal".into(),
            current_stage: "implement".into(),
            status: "queued".into(),
            assigned_queue: Some("coding.muse-db-primary".into()),
            lease_holder: None,
            lease_token: None,
            lease_expires_at: None,
            version: 1,
            last_seq: 1,
            overview: json!({"title": "Internal secret task", "mode": "implement"}),
            ts,
        },
    );

    // 2. Seeded internal head with internal pinned_recipe + child PeerReview.
    let seeded_int_id = Uuid::new_v4();
    let seeded_child_id = Uuid::new_v4();
    state
        .coding_task_recipes
        .lock()
        .unwrap()
        .insert(seeded_int_id, internal_pinned_recipe());
    state.heads.lock().unwrap().insert(
        seeded_int_id,
        FakeHead {
            correlation_id: seeded_int_id,
            parent_correlation_id: None,
            owner_id: "leo".into(),
            project_alias: "homelab".into(),
            lifecycle_kind: "coding_task".into(),
            visibility_boundary: "internal".into(),
            current_stage: "implement".into(),
            status: "queued".into(),
            assigned_queue: Some("coding.muse-db-primary".into()),
            lease_holder: None,
            lease_token: None,
            lease_expires_at: None,
            version: 1,
            last_seq: 1,
            overview: json!({"seeded": true, "mode": "implement", "agent_profile": "muse-db-primary"}),
            ts,
        },
    );
    state.heads.lock().unwrap().insert(
        seeded_child_id,
        FakeHead {
            correlation_id: seeded_child_id,
            parent_correlation_id: Some(seeded_int_id),
            owner_id: "leo".into(),
            project_alias: "homelab".into(),
            lifecycle_kind: "peer_review".into(),
            visibility_boundary: "internal".into(),
            current_stage: "local".into(),
            status: "queued".into(),
            assigned_queue: Some("review.verify".into()),
            lease_holder: None,
            lease_token: None,
            lease_expires_at: None,
            version: 1,
            last_seq: 1,
            overview: json!({"task_id": seeded_int_id.to_string(), "phase": "local"}),
            ts,
        },
    );

    // 3. Seeded internal head with NO pin at all (no coding_tasks row).
    let unpinned_seeded_id = Uuid::new_v4();
    state.heads.lock().unwrap().insert(
        unpinned_seeded_id,
        FakeHead {
            correlation_id: unpinned_seeded_id,
            parent_correlation_id: None,
            owner_id: "leo".into(),
            project_alias: "homelab".into(),
            lifecycle_kind: "coding_task".into(),
            visibility_boundary: "internal".into(),
            current_stage: "implement".into(),
            status: "queued".into(),
            assigned_queue: Some("coding.muse-db-primary".into()),
            lease_holder: None,
            lease_token: None,
            lease_expires_at: None,
            version: 1,
            last_seq: 1,
            overview: json!({"seeded": true, "mode": "implement", "agent_profile": "muse-db-primary"}),
            ts,
        },
    );

    // 4. First insert of pre-Slice-2 historically internal task when today's catalog alias is external.
    let first_insert_int_id = Uuid::new_v4();
    state
        .coding_task_recipes
        .lock()
        .unwrap()
        .insert(first_insert_int_id, internal_pinned_recipe());

    for (tid, key) in [
        (submitted_int_id, "r2c-cancel-submitted"),
        (seeded_int_id, "r2c-cancel-seeded-int"),
        (unpinned_seeded_id, "r2c-cancel-unpinned-seeded"),
        (first_insert_int_id, "r2c-cancel-first-insert-int"),
    ] {
        let req = CancelRequest {
            project_alias: "homelab".into(),
            task_id: tid,
            expected_revision: 1,
            idempotency_key: key.into(),
            actor: Actor {
                kind: ActorKind::Operator,
                id: "leo".into(),
            },
            cause: None,
        };
        let mut h = StatefulHandle(&state);
        let mut tx = Tx::new(&mut h);
        on_cancel(
            &mut tx,
            &store,
            &req,
            "implement",
            "muse-db-primary",
            "operator_request",
            Uuid::new_v4(),
        )
        .unwrap();
    }

    let heads = state.heads.lock().unwrap();
    assert_eq!(
        heads[&submitted_int_id].visibility_boundary, "internal",
        "Item C: cancel carrying today's External catalog alias must NEVER promote an existing non-seeded internal head"
    );
    assert_eq!(
        heads[&seeded_int_id].visibility_boundary, "internal",
        "Item C: cancel carrying today's External catalog alias must NEVER promote a seeded head whose own pinned_recipe is internal"
    );
    assert_eq!(
        heads[&seeded_child_id].visibility_boundary, "internal",
        "Item C: child PeerReview of historically internal head must stay internal"
    );
    assert_eq!(
        heads[&unpinned_seeded_id].visibility_boundary, "internal",
        "Item C: a head with no pin and no historical evidence must NOT be promoted on catalog alias evidence alone"
    );
    assert_eq!(
        heads[&first_insert_int_id].visibility_boundary, "internal",
        "Item C: first insert of historically internal task must stay internal despite External catalog alias"
    );
}

#[test]
fn round2_item_b_publish_recovery_uses_authoritative_pre_publish_sql_expiry_not_stale_claim() {
    let state = Arc::new(StatefulKernelSql::default());
    let task_id = Uuid::new_v4();
    let attempt_id = Uuid::new_v4();
    let attempt_token = Uuid::new_v4();
    let base_us = (Utc::now().timestamp_micros() / 1_000_000) * 1_000_000;
    let now = DateTime::from_timestamp_micros(base_us).expect("microsecond timestamp");

    // Original claim carried a stale earlier expiry (T + 10s), while a legacy progress
    // renewal extended coding_attempts.lease_expires_at in SQL to T + 55.432109s.
    let stale_claim_exp = now + Duration::seconds(10);
    let sql_renewed_exp = now + Duration::milliseconds(55_432) + Duration::microseconds(109);
    let stale_str = stale_claim_exp.to_rfc3339_opts(SecondsFormat::Micros, true);

    let mut claim = sample_external_claim(task_id, internal_pinned_recipe());
    claim.agent_profile = "codex-author".into();
    claim.attempt_id = attempt_id;
    claim.attempt_token = attempt_token;
    claim.lease_expires_at = stale_str.clone();
    claim.deadline_at = stale_str;

    state
        .attempt_leases
        .lock()
        .unwrap()
        .insert(attempt_id, sql_renewed_exp);
    *state.next_publish_receipt.lock().unwrap() = Some(json!({
        "task_id": task_id.to_string(),
        "project_alias": "homelab",
        "attempt_id": attempt_id.to_string(),
        "outcome": "awaiting_review",
        "outcome_digest": "a".repeat(64),
        "revision": 2,
        "status": "awaiting_review",
        "result": null
    }));

    // No leased mirror exists yet (pre-cutover recovery path!).
    let factory = DatabaseSessionFactory::with_provider(
        PgConfig::new("leo"),
        Arc::new(ArcStatefulProvider(state.clone())),
    )
    .with_kernel_dual_write(true);
    let mut worker = WorkerApi::new(factory.create().unwrap());
    let stop_proof = StopProof {
        unit_name: claim.unit_name.clone(),
        scope_stopped: true,
        source: "systemd".into(),
        checked_at: now.to_rfc3339_opts(SecondsFormat::Micros, true),
    };
    let receipt = worker
        .publish(
            &claim,
            "awaiting_review",
            Some(&ResultManifest {
                sha256: "b".repeat(64),
                byte_count: 16,
                chunk_count: 1,
            }),
            None,
            "Published after progress renewal",
            &stop_proof,
            None,
        )
        .unwrap()
        .expect("publish receipt");
    assert_eq!(receipt.status, "awaiting_review");

    let writes = state.lease_expiry_writes.lock().unwrap();
    let recovered_claim_exp = writes
        .iter()
        .find_map(|(id, exp)| (*id == task_id).then_some(*exp).flatten())
        .expect("publish recovery must write recovered lease expiry before final transition");
    assert_eq!(
        recovered_claim_exp, sql_renewed_exp,
        "Item B(1): publish recovery must use authoritative pre-publish SQL lease_expires_at (got={recovered_claim_exp}, sql={sql_renewed_exp}, stale_claim={stale_claim_exp})"
    );
    assert_eq!(state.heads.lock().unwrap()[&task_id].status, "blocked");
    assert_eq!(state.heads.lock().unwrap()[&task_id].lease_expires_at, None);
}

#[test]
fn round2_item_b_review_finish_recovery_uses_authoritative_pre_finish_sql_expiry_not_updated_at() {
    let state = Arc::new(StatefulKernelSql::default());
    let task_id = Uuid::new_v4();
    let review_id = Uuid::new_v4();
    let lease_token = Uuid::new_v4();
    let base_us = (Utc::now().timestamp_micros() / 1_000_000) * 1_000_000;
    let now = DateTime::from_timestamp_micros(base_us).expect("microsecond timestamp");

    let sql_review_lease_exp = now + Duration::milliseconds(48_765) + Duration::microseconds(432);
    let post_finish_updated_at = now + Duration::milliseconds(1_111) + Duration::microseconds(222);

    state
        .review_leases
        .lock()
        .unwrap()
        .insert(review_id, sql_review_lease_exp);
    state
        .review_updated_at
        .lock()
        .unwrap()
        .insert(review_id, post_finish_updated_at);
    *state.next_review_finish_receipt.lock().unwrap() = Some(json!({
        "review_id": review_id.to_string(),
        "status": "awaiting_review"
    }));

    let job = json!({
        "review_id": review_id.to_string(),
        "task_id": task_id.to_string(),
        "attempt_id": Uuid::new_v4().to_string(),
        "project_alias": "homelab",
        "phase": "local",
        "lease_token": lease_token.to_string(),
        "status": "checking"
    });

    // No leased review mirror exists yet (pre-cutover recovery path!).
    let factory = DatabaseSessionFactory::with_provider(
        PgConfig::new("leo"),
        Arc::new(ArcStatefulProvider(state.clone())),
    )
    .with_kernel_dual_write(true);
    let rev_store = PgReviewStore::new(factory);
    let receipt = rev_store
        .review_finish(
            &job,
            &json!({
                "disposition": "awaiting_review",
                "summary": "Verified cleanly",
                "findings": []
            }),
        )
        .unwrap();
    assert_eq!(receipt["status"], "awaiting_review");

    let writes = state.lease_expiry_writes.lock().unwrap();
    let recovered_claim_exp = writes
        .iter()
        .find_map(|(id, exp)| (*id == review_id).then_some(*exp).flatten())
        .expect(
            "review_finish recovery must write recovered lease expiry before verdict transition",
        );
    assert_eq!(
        recovered_claim_exp, sql_review_lease_exp,
        "Item B(2): review_finish recovery must use authoritative pre-finish SQL lease_expires_at, NOT post-finish updated_at (got={recovered_claim_exp}, sql={sql_review_lease_exp}, updated_at={post_finish_updated_at})"
    );
    assert_eq!(state.heads.lock().unwrap()[&review_id].status, "succeeded");
    assert_eq!(
        state.heads.lock().unwrap()[&review_id].lease_expires_at,
        None
    );
}

#[test]
fn round2_item_b_overlong_pre_fix_mirror_reconciles_down_on_worker_and_review_claim_and_renew() {
    let state = Arc::new(StatefulKernelSql::default());
    let task_id = Uuid::new_v4();
    let attempt_id = Uuid::new_v4();
    let attempt_token = Uuid::new_v4();
    let review_id = Uuid::new_v4();
    let review_token = Uuid::new_v4();
    let base_us = (Utc::now().timestamp_micros() / 1_000_000) * 1_000_000;
    let now = DateTime::from_timestamp_micros(base_us).expect("microsecond timestamp");

    // Pre-fix mirror holds an OVERLONG expiry (T + 12.900s) that rounded past the near deadline.
    let overlong_worker_exp = now + Duration::milliseconds(12_900);
    let sql_capped_worker_exp = now + Duration::milliseconds(12_123) + Duration::microseconds(456);
    let sql_renewed_capped_exp = now + Duration::milliseconds(12_456) + Duration::microseconds(789);

    state.heads.lock().unwrap().insert(
        task_id,
        FakeHead {
            correlation_id: task_id,
            parent_correlation_id: None,
            owner_id: "leo".into(),
            project_alias: "homelab".into(),
            lifecycle_kind: "coding_task".into(),
            visibility_boundary: "internal".into(),
            current_stage: "implement".into(),
            status: "leased".into(),
            assigned_queue: Some("coding.codex-author".into()),
            lease_holder: Some("worker-1".into()),
            lease_token: Some(attempt_token),
            lease_expires_at: Some(overlong_worker_exp),
            version: 2,
            last_seq: 2,
            overview: json!({"mode": "implement"}),
            ts: now,
        },
    );

    let mut claim = sample_external_claim(task_id, internal_pinned_recipe());
    claim.agent_profile = "codex-author".into();
    claim.attempt_id = attempt_id;
    claim.attempt_token = attempt_token;
    claim.lease_expires_at = sql_capped_worker_exp.to_rfc3339_opts(SecondsFormat::Micros, true);
    claim.deadline_at = claim.lease_expires_at.clone();

    // 1. Worker renew starting from overlong mirror (12.900s > SQL 12.456789s) must reconcile DOWN!
    state
        .attempt_leases
        .lock()
        .unwrap()
        .insert(attempt_id, sql_renewed_capped_exp);
    let factory = DatabaseSessionFactory::with_provider(
        PgConfig::new("leo"),
        Arc::new(ArcStatefulProvider(state.clone())),
    )
    .with_kernel_dual_write(true);
    let mut worker = WorkerApi::new(factory.create().unwrap());
    assert!(worker.renew(&claim).unwrap());
    assert_eq!(
        state.heads.lock().unwrap()[&task_id].lease_expires_at,
        Some(sql_renewed_capped_exp),
        "Item B(3): WorkerApi::renew must reconcile an overlong pre-fix mirror DOWN to authoritative SQL expiry"
    );

    // 2. Same-token coding claim starting from an overlong mirror (12.456789s > SQL 12.123456s) must reconcile DOWN!
    {
        let mut h = StatefulHandle(&state);
        let mut tx = Tx::new(&mut h);
        on_worker_claim(&mut tx, true, "leo", &claim).unwrap();
    }
    assert_eq!(
        state.heads.lock().unwrap()[&task_id].lease_expires_at,
        Some(sql_capped_worker_exp),
        "Item B(3): same-token on_worker_claim must reconcile an overlong mirror DOWN to authoritative SQL expiry"
    );

    // 3. Review mirror starting from an overlong pre-fix 60s expiry -> review_claim & review_renew must reconcile DOWN!
    let overlong_review_exp = now + Duration::seconds(60);
    let sql_review_claim_exp = now + Duration::milliseconds(35_222) + Duration::microseconds(333);
    let sql_review_renew_exp = now + Duration::milliseconds(42_111) + Duration::microseconds(222);

    state.heads.lock().unwrap().insert(
        review_id,
        FakeHead {
            correlation_id: review_id,
            parent_correlation_id: Some(task_id),
            owner_id: "leo".into(),
            project_alias: "homelab".into(),
            lifecycle_kind: "peer_review".into(),
            visibility_boundary: "internal".into(),
            current_stage: "local".into(),
            status: "leased".into(),
            assigned_queue: Some("review.verify".into()),
            lease_holder: Some("reconciler-1".into()),
            lease_token: Some(review_token),
            lease_expires_at: Some(overlong_review_exp),
            version: 2,
            last_seq: 2,
            overview: json!({"task_id": task_id.to_string(), "phase": "local"}),
            ts: now,
        },
    );
    let review_job = json!({
        "review_id": review_id.to_string(),
        "task_id": task_id.to_string(),
        "attempt_id": attempt_id.to_string(),
        "project_alias": "homelab",
        "phase": "local",
        "lease_token": review_token.to_string(),
        "status": "checking"
    });
    state
        .review_leases
        .lock()
        .unwrap()
        .insert(review_id, sql_review_renew_exp);
    let rev_store = PgReviewStore::new(factory.clone());
    assert!(rev_store.review_renew(&review_job).unwrap());
    assert_eq!(
        state.heads.lock().unwrap()[&review_id].lease_expires_at,
        Some(sql_review_renew_exp),
        "Item B(3): review_renew must reconcile an overlong pre-fix mirror DOWN to authoritative SQL expiry"
    );

    state
        .review_leases
        .lock()
        .unwrap()
        .insert(review_id, sql_review_claim_exp);
    *state.next_review_claim_job.lock().unwrap() = Some(review_job);
    let pub_store = PgPublicationStore::with_sessions(factory);
    assert!(pub_store.review_claim("reconciler-1").unwrap().is_some());
    assert_eq!(
        state.heads.lock().unwrap()[&review_id].lease_expires_at,
        Some(sql_review_claim_exp),
        "Item B(3): same-token review_claim must reconcile an overlong mirror DOWN to authoritative SQL expiry"
    );
}

#[test]
fn round2_item_d_migration_0086_closes_direct_sub_events_artifact_bypass_without_mutating_0083_0085(
) {
    let repo_root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../..")
        .canonicalize()
        .unwrap();
    let sql_dir = repo_root.join("src/resources/deploy/mission-control/sql");
    let apply_sql = std::fs::read_to_string(sql_dir.join("apply.sql")).unwrap();
    let grant_sql = std::fs::read_to_string(sql_dir.join("management/grant-runner.sql")).unwrap();
    let verify_sql =
        std::fs::read_to_string(sql_dir.join("management/verify-fsm-event-kernel.sql")).unwrap();
    let mig_86_path =
        sql_dir.join("migrations/0086_fsm_kernel_sub_events_artifact_entitlement.sql");
    let mig_86 = std::fs::read_to_string(&mig_86_path).unwrap_or_else(|e| {
        panic!(
            "Item D: expected additive migration 0086 at {}: {e}",
            mig_86_path.display()
        )
    });

    // Wired in apply.sql strictly after 0085; REQUIRED_MIGRATION stays at 83 (additive DB hardening).
    let pos_85 = apply_sql
        .find("migrations/0085_fsm_kernel_artifact_boundary_rls.sql")
        .expect("0085 in apply.sql");
    let pos_86 = apply_sql
        .find("migrations/0086_fsm_kernel_sub_events_artifact_entitlement.sql")
        .expect("0086 wired in apply.sql");
    assert!(pos_86 > pos_85, "0086 must execute after 0085");
    assert!(apply_sql.contains("VALUES(86,'fsm_kernel_sub_events_artifact_entitlement')"));
    assert_eq!(crate::dao::schema_admission::REQUIRED_MIGRATION, 83);

    // Migration 0086 enforces hash-matching proof on artifacts BEFORE INSERT (even across ON CONFLICT DO NOTHING)
    // and enforces a RESTRICTIVE INSERT RLS policy on sub_events via SECURITY DEFINER helper (avoiding RLS recursion).
    assert!(mig_86.contains("CREATE TABLE forge_kernel.artifact_tx_proofs"));
    assert!(mig_86.contains("REVOKE ALL ON TABLE forge_kernel.artifact_tx_proofs FROM PUBLIC"));
    assert!(mig_86.contains("pg_catalog.encode(pg_catalog.sha256(NEW.body), 'hex')"));
    assert!(mig_86.contains("BEFORE INSERT ON forge_kernel.artifacts"));
    assert!(
        mig_86.contains("CREATE POLICY sub_events_artifact_entitlement ON forge_kernel.sub_events")
    );
    assert!(mig_86.contains("AS RESTRICTIVE"));
    assert!(mig_86.contains("FOR INSERT"));
    assert!(mig_86.contains("forge_kernel._sub_event_artifact_entitled(artifact_sha256)"));
    assert!(mig_86.contains("SECURITY DEFINER"));
    assert!(mig_86.contains("SET search_path = pg_catalog, pg_temp"));

    // Verify script and grant-runner.sql both cover migration 86.
    assert!(verify_sql.contains("version = 86"));
    assert!(verify_sql.contains("sub_events_artifact_entitlement"));
    assert!(verify_sql.contains("artifact_tx_proofs"));
    assert!(verify_sql.contains("artifacts_record_insert_proof"));
    assert!(grant_sql.contains("version=86"));
    assert!(grant_sql.contains("_sub_event_artifact_entitled"));
}
