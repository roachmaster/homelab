//! Offline regression tests for kernel round 3 (Codex confirm158 Item B residuals B1 & B2).

use super::kernel_dual_write::{on_review_claim, on_worker_claim};
use super::kernel_dual_write_confirm_tests::sample_external_claim;
use super::kernel_dual_write_round3_double::{
    FakeSubEvent, Round3Provider, Round3Sql, Round3TxHandle,
};
use super::kernel_store::PgKernelStore;
use super::worker::{ResultManifest, StopProof, WorkerApi};
use crate::boot::DatabaseSessionFactory;
use crate::config::PgConfig;
use crate::io_client::TransactionMode;
use crate::review_store::PgReviewStore;
use crate::tx::Tx;
use chrono::{DateTime, Duration, SecondsFormat, Utc};
use forge_core::provider::Factory;
use forge_work::kernel::{
    build_coding_claim_spec, build_review_claim_spec, KernelError, VisibilityBoundary,
    DEFAULT_CODING_LEASE_TTL_SECS, DEFAULT_REVIEW_LEASE_TTL_SECS,
};
use forge_work::worker::review_ports::ReviewStorePort;
use serde_json::{json, Value};
use std::sync::Arc;
use uuid::Uuid;

fn internal_pinned_recipe() -> Value {
    json!({
        "version": 2,
        "backend": "codex",
        "model": "gpt-5",
        "resource_profile": "forge-coding-v10",
        "mode": "implement"
    })
}

fn requeue_head_keeping_history(db: &Round3Sql, corr: Uuid, queue: &str) {
    let mut st = db.committed.lock().unwrap();
    let head = st.heads.get_mut(&corr).expect("head must exist to requeue");
    head.status = "queued".into();
    head.assigned_queue = Some(queue.into());
    head.lease_holder = None;
    head.lease_token = None;
    head.lease_expires_at = None;
    head.version += 1;
    head.last_seq += 1;
}

#[test]
fn round3_b1_publish_recovery_under_interleaved_renewal_writes_renewed_expiry() {
    let db = Arc::new(Round3Sql::default());
    let task_id = Uuid::new_v4();
    let attempt_id = Uuid::new_v4();
    let attempt_token = Uuid::new_v4();
    let base_us = (Utc::now().timestamp_micros() / 1_000_000) * 1_000_000;
    let now = DateTime::from_timestamp_micros(base_us).expect("microsecond timestamp");

    let initial_sql_exp = now + Duration::milliseconds(20_111) + Duration::microseconds(222);
    let renewed_sql_exp = now + Duration::milliseconds(80_333) + Duration::microseconds(444);

    let mut claim = sample_external_claim(task_id, internal_pinned_recipe());
    claim.agent_profile = "codex-author".into();
    claim.attempt_id = attempt_id;
    claim.attempt_token = attempt_token;
    claim.lease_expires_at = initial_sql_exp.to_rfc3339_opts(SecondsFormat::Micros, true);
    claim.deadline_at = (now + Duration::seconds(600)).to_rfc3339_opts(SecondsFormat::Micros, true);

    db.committed
        .lock()
        .unwrap()
        .attempt_leases
        .insert(attempt_id, initial_sql_exp);
    *db.interleave_attempt_renewal.lock().unwrap() = Some((attempt_id, renewed_sql_exp));
    *db.next_publish_receipt.lock().unwrap() = Some(json!({
        "task_id": task_id.to_string(),
        "project_alias": "homelab",
        "attempt_id": attempt_id.to_string(),
        "outcome": "awaiting_review",
        "outcome_digest": "a".repeat(64),
        "revision": 2,
        "status": "awaiting_review",
        "result": null
    }));

    let factory = DatabaseSessionFactory::with_provider(
        PgConfig::new("leo"),
        Arc::new(Round3Provider(db.clone())),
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
            "Published after interleaved renewal",
            &stop_proof,
            None,
        )
        .unwrap()
        .expect("publish receipt");
    assert_eq!(receipt.status, "awaiting_review");

    let st = db.committed.lock().unwrap();
    let recovered_exp = st
        .lease_expiry_writes
        .iter()
        .find_map(|(id, exp)| (*id == task_id).then_some(*exp).flatten())
        .expect("publish recovery must write recovered lease expiry");
    assert_eq!(
        recovered_exp, renewed_sql_exp,
        "B1: publish recovery claim must carry renewed SQL expiry (got={recovered_exp}, renewed={renewed_sql_exp}, stale={initial_sql_exp})"
    );
    assert_eq!(st.heads[&task_id].status, "blocked");
    assert_eq!(st.heads[&task_id].lease_expires_at, None);
    assert_eq!(
        *db.tx_modes.lock().unwrap(),
        vec![
            TransactionMode::RepeatableRead,
            TransactionMode::RepeatableRead
        ]
    );
}

#[test]
fn round3_b1_review_finish_recovery_under_interleaved_renewal_writes_renewed_expiry() {
    let db = Arc::new(Round3Sql::default());
    let task_id = Uuid::new_v4();
    let review_id = Uuid::new_v4();
    let lease_token = Uuid::new_v4();
    let base_us = (Utc::now().timestamp_micros() / 1_000_000) * 1_000_000;
    let now = DateTime::from_timestamp_micros(base_us).expect("microsecond timestamp");

    let initial_sql_exp = now + Duration::milliseconds(25_111) + Duration::microseconds(333);
    let renewed_sql_exp = now + Duration::milliseconds(85_444) + Duration::microseconds(555);

    {
        let mut st = db.committed.lock().unwrap();
        st.review_leases.insert(review_id, initial_sql_exp);
        st.review_workers
            .insert(review_id, "reconciler-r3".to_string());
    }
    *db.interleave_review_renewal.lock().unwrap() = Some((review_id, renewed_sql_exp));
    *db.next_review_finish_receipt.lock().unwrap() = Some(json!({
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

    let factory = DatabaseSessionFactory::with_provider(
        PgConfig::new("leo"),
        Arc::new(Round3Provider(db.clone())),
    )
    .with_kernel_dual_write(true);
    let rev_store = PgReviewStore::new(factory);
    let receipt = rev_store
        .review_finish(
            &job,
            &json!({
                "disposition": "awaiting_review",
                "summary": "Verified after interleaved renewal",
                "findings": []
            }),
        )
        .unwrap();
    assert_eq!(receipt["status"], "awaiting_review");

    let st = db.committed.lock().unwrap();
    let recovered_exp = st
        .lease_expiry_writes
        .iter()
        .find_map(|(id, exp)| (*id == review_id).then_some(*exp).flatten())
        .expect("review_finish recovery must write recovered lease expiry");
    assert_eq!(
        recovered_exp, renewed_sql_exp,
        "B1: review_finish recovery claim must carry renewed SQL expiry (got={recovered_exp}, renewed={renewed_sql_exp}, stale={initial_sql_exp})"
    );
    assert_eq!(st.heads[&review_id].status, "succeeded");
    assert_eq!(st.heads[&review_id].lease_expires_at, None);
    assert_eq!(
        *db.tx_modes.lock().unwrap(),
        vec![
            TransactionMode::RepeatableRead,
            TransactionMode::RepeatableRead
        ]
    );
}

#[test]
fn round3_b2_publish_recovery_succeeds_with_retained_claim_event_on_requeued_head() {
    let db = Arc::new(Round3Sql::default());
    let task_id = Uuid::new_v4();
    let attempt_id = Uuid::new_v4();
    let attempt_token = Uuid::new_v4();
    let base_us = (Utc::now().timestamp_micros() / 1_000_000) * 1_000_000;
    let now = DateTime::from_timestamp_micros(base_us).expect("microsecond timestamp");
    let initial_exp = now + Duration::milliseconds(20_111) + Duration::microseconds(111);
    let renewed_exp = now + Duration::milliseconds(75_654) + Duration::microseconds(321);

    let mut claim = sample_external_claim(task_id, internal_pinned_recipe());
    claim.agent_profile = "codex-author".into();
    claim.attempt_id = attempt_id;
    claim.attempt_token = attempt_token;
    claim.lease_expires_at = initial_exp.to_rfc3339_opts(SecondsFormat::Micros, true);
    claim.deadline_at = (now + Duration::seconds(600)).to_rfc3339_opts(SecondsFormat::Micros, true);

    {
        let mut handle = Round3TxHandle::begin(&db, TransactionMode::Default);
        let mut tx = Tx::new(&mut handle);
        on_worker_claim(&mut tx, true, "leo", &claim).unwrap();
        handle.commit();
    }
    let orig_key = format!("claim:{attempt_id}");
    requeue_head_keeping_history(&db, task_id, "coding.codex-author");
    {
        let mut st = db.committed.lock().unwrap();
        st.attempt_leases.insert(attempt_id, renewed_exp);
        st.lease_expiry_writes.clear();
    }
    *db.next_publish_receipt.lock().unwrap() = Some(json!({
        "task_id": task_id.to_string(),
        "project_alias": "homelab",
        "attempt_id": attempt_id.to_string(),
        "outcome": "awaiting_review",
        "outcome_digest": "c".repeat(64),
        "revision": 2,
        "status": "awaiting_review",
        "result": null
    }));

    // Normal exact-expiry claim on a requeued head with retained claim event MUST still reject.
    {
        let mut handle = Round3TxHandle::begin(&db, TransactionMode::Default);
        let mut tx = Tx::new(&mut handle);
        let spec = build_coding_claim_spec(
            &claim.agent_profile,
            &claim.worker_id,
            attempt_id,
            attempt_token,
            DEFAULT_CODING_LEASE_TTL_SECS,
            now.timestamp_millis(),
        );
        let err = PgKernelStore::claim_by_id_at_expiry_in_tx(
            &mut tx,
            "leo",
            VisibilityBoundary::Internal,
            task_id,
            spec,
            renewed_exp,
        )
        .unwrap_err();
        assert!(matches!(err, KernelError::Conflict(_)));
    }

    // Foreign recovery claim (mismatched holder or token) MUST STILL be rejected.
    {
        let mut handle = Round3TxHandle::begin(&db, TransactionMode::Default);
        let mut tx = Tx::new(&mut handle);
        let wrong_holder = build_coding_claim_spec(
            &claim.agent_profile,
            "foreign-worker",
            attempt_id,
            attempt_token,
            DEFAULT_CODING_LEASE_TTL_SECS,
            now.timestamp_millis(),
        );
        assert!(matches!(
            PgKernelStore::recover_claim_by_id_at_expiry_in_tx(
                &mut tx,
                "leo",
                VisibilityBoundary::Internal,
                task_id,
                wrong_holder,
                renewed_exp,
            ),
            Err(KernelError::Conflict(_))
        ));
        let wrong_token = build_coding_claim_spec(
            &claim.agent_profile,
            &claim.worker_id,
            attempt_id,
            Uuid::new_v4(),
            DEFAULT_CODING_LEASE_TTL_SECS,
            now.timestamp_millis(),
        );
        assert!(matches!(
            PgKernelStore::recover_claim_by_id_at_expiry_in_tx(
                &mut tx,
                "leo",
                VisibilityBoundary::Internal,
                task_id,
                wrong_token,
                renewed_exp,
            ),
            Err(KernelError::Conflict(_))
        ));
    }

    let factory = DatabaseSessionFactory::with_provider(
        PgConfig::new("leo"),
        Arc::new(Round3Provider(db.clone())),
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
                sha256: "d".repeat(64),
                byte_count: 16,
                chunk_count: 1,
            }),
            None,
            "Published after head requeue with retained claim history",
            &stop_proof,
            None,
        )
        .expect("B2: publish recovery on requeued head with retained claim event must succeed")
        .expect("publish receipt");
    assert_eq!(receipt.status, "awaiting_review");

    let st = db.committed.lock().unwrap();
    let recovered_exp = st
        .lease_expiry_writes
        .iter()
        .find_map(|(id, exp)| (*id == task_id).then_some(*exp).flatten())
        .expect("publish recovery must write recovered lease_expires_at");
    assert_eq!(recovered_exp, renewed_exp);
    let leased_events: Vec<&FakeSubEvent> = st
        .sub_events
        .iter()
        .filter(|ev| ev.correlation_id == task_id && ev.node_kind == "stage.leased")
        .collect();
    assert_eq!(leased_events.len(), 2);
    assert_eq!(leased_events[0].idempotency_key, orig_key);
    assert_eq!(leased_events[1].causation_ids, vec![attempt_id]);
    assert_eq!(st.heads[&task_id].status, "blocked");
    assert_eq!(st.heads[&task_id].lease_expires_at, None);
}

#[test]
fn round3_b2_review_renew_and_finish_recovery_succeed_with_retained_claim_and_holder_rules() {
    let db = Arc::new(Round3Sql::default());
    let task_id = Uuid::new_v4();
    let review_id = Uuid::new_v4();
    let lease_token = Uuid::new_v4();
    let base_us = (Utc::now().timestamp_micros() / 1_000_000) * 1_000_000;
    let now = DateTime::from_timestamp_micros(base_us).expect("microsecond timestamp");
    let initial_exp = now + Duration::milliseconds(20_222) + Duration::microseconds(222);
    let renew_exp = now + Duration::milliseconds(61_333) + Duration::microseconds(333);
    let finish_exp = now + Duration::milliseconds(88_444) + Duration::microseconds(444);

    let job = json!({
        "review_id": review_id.to_string(),
        "task_id": task_id.to_string(),
        "attempt_id": Uuid::new_v4().to_string(),
        "project_alias": "homelab",
        "phase": "local",
        "lease_token": lease_token.to_string(),
        "status": "checking"
    });

    {
        let mut handle = Round3TxHandle::begin(&db, TransactionMode::Default);
        let mut tx = Tx::new(&mut handle);
        on_review_claim(&mut tx, true, "leo", "reconciler-r3", &job, initial_exp).unwrap();
        handle.commit();
    }
    requeue_head_keeping_history(&db, review_id, "review.verify");
    {
        let mut st = db.committed.lock().unwrap();
        st.review_leases.insert(review_id, renew_exp);
        st.review_workers
            .insert(review_id, "reconciler-r3".to_string());
        st.lease_expiry_writes.clear();
    }

    // Foreign review recovery holder must still fail closed.
    {
        let mut handle = Round3TxHandle::begin(&db, TransactionMode::Default);
        let mut tx = Tx::new(&mut handle);
        let foreign_spec = build_review_claim_spec(
            "foreign-reconciler",
            lease_token,
            DEFAULT_REVIEW_LEASE_TTL_SECS,
            now.timestamp_millis(),
        );
        assert!(matches!(
            PgKernelStore::recover_claim_by_id_at_expiry_in_tx(
                &mut tx,
                "leo",
                VisibilityBoundary::Internal,
                review_id,
                foreign_spec,
                renew_exp,
            ),
            Err(KernelError::Conflict(_))
        ));
    }

    let factory = DatabaseSessionFactory::with_provider(
        PgConfig::new("leo"),
        Arc::new(Round3Provider(db.clone())),
    )
    .with_kernel_dual_write(true);
    let rev_store = PgReviewStore::new(factory);

    assert!(rev_store.review_renew(&job).unwrap());
    {
        let st = db.committed.lock().unwrap();
        assert_eq!(st.heads[&review_id].status, "leased");
        assert_eq!(
            st.heads[&review_id].lease_holder.as_deref(),
            Some("reconciler-r3")
        );
        assert_eq!(st.heads[&review_id].lease_expires_at, Some(renew_exp));
    }

    requeue_head_keeping_history(&db, review_id, "review.verify");
    {
        let mut st = db.committed.lock().unwrap();
        st.review_leases.insert(review_id, finish_exp);
        st.lease_expiry_writes.clear();
    }
    *db.next_review_finish_receipt.lock().unwrap() = Some(json!({
        "review_id": review_id.to_string(),
        "status": "awaiting_review"
    }));
    let receipt = rev_store
        .review_finish(
            &job,
            &json!({
                "disposition": "awaiting_review",
                "summary": "Finished after requeue with retained claim history",
                "findings": []
            }),
        )
        .unwrap();
    assert_eq!(receipt["status"], "awaiting_review");

    let st = db.committed.lock().unwrap();
    let recovered_exp = st
        .lease_expiry_writes
        .iter()
        .find_map(|(id, exp)| (*id == review_id).then_some(*exp).flatten())
        .expect("review_finish recovery must write recovered lease_expires_at");
    assert_eq!(recovered_exp, finish_exp);
    let leased_events: Vec<&FakeSubEvent> = st
        .sub_events
        .iter()
        .filter(|ev| ev.correlation_id == review_id && ev.node_kind == "stage.leased")
        .collect();
    assert_eq!(leased_events.len(), 3);
    assert_eq!(leased_events[2].actor_id, "reconciler-r3");
    assert_eq!(st.heads[&review_id].status, "succeeded");
    assert_eq!(st.heads[&review_id].lease_expires_at, None);
}
