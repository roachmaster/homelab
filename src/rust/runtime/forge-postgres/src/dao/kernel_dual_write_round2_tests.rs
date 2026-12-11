//! Offline regression tests for defect round 2 (Codex PR #149 confirmation residuals A, B, C, D).

use super::kernel_dual_write::{on_cancel, on_review_claim};
use super::kernel_dual_write_confirm_tests::{
    external_pinned_recipe, FakeHead, StatefulHandle, StatefulKernelSql,
};
use crate::tx::Tx;
use crate::work_store::{PgWorkStore, ReviewPolicy};
use chrono::{Duration, Utc};
use forge_work::work_actors::{Actor, ActorKind};
use forge_work::work_config::parse_work_config;
use forge_work::work_requests::CancelRequest;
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
