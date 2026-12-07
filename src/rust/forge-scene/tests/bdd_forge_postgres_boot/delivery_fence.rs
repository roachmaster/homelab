//! Drive the installed scoped external store through a strict PostgreSQL wire fixture.
use super::scripted_db::{
    jsonb_row, BoundParam as Param, ExpectedStatement as Stmt, ScriptedDatabase, TransactionOutcome,
};
use forge_postgres::{
    boot::DatabaseSessionFactory, external_delivery_adapter::PgExternalDeliveryStoreFactory,
    io_client::TransactionMode, PgConfig,
};
use forge_work::publication::external_delivery::{DeliveryStoreError, ExternalDeliveryStorePort};
use serde_json::{json, Value};
use std::sync::Arc;
use uuid::Uuid;

const CLAIM: &str =
    "SELECT to_jsonb(forge_coding_reconciler_api.external_delivery_claim_v3($1, $2))";
const RENEW: &str = "SELECT to_jsonb(forge_external_workflow_delivery_api.renew($1, $2, $3))";
const CHECKPOINT: &str =
    "SELECT to_jsonb(forge_external_workflow_delivery_api.checkpoint($1, $2, $3, $4))";
const OBSERVE_RENEW: &str =
    "SELECT to_jsonb(forge_coding_reconciler_api.external_observation_renew($1, $2, $3))";
const OBSERVE_CHECKPOINT: &str =
    "SELECT to_jsonb(forge_coding_reconciler_api.external_observation_checkpoint($1, $2, $3, $4))";

fn call(db: &ScriptedDatabase, sql: &'static str, params: Vec<Param>, reply: Option<&Value>) {
    db.expect_tx(
        TransactionMode::Default,
        [
            Stmt::execute("SET LOCAL lock_timeout='5s'", vec![], 0),
            Stmt::execute("SET LOCAL statement_timeout='10s'", vec![], 0),
            Stmt::optional_row(sql, params, reply.map(|v| jsonb_row("to_jsonb", v))),
        ],
    );
}

#[test]
fn valid_and_malformed_generations_follow_the_scoped_external_and_observation_protocols() {
    let db = ScriptedDatabase::default();
    let sessions =
        DatabaseSessionFactory::with_provider(PgConfig::new("owner"), Arc::new(db.clone()));
    let mut store = PgExternalDeliveryStoreFactory::with_sessions(sessions, "owner")
        .unwrap()
        .create();
    for (kind, renew, checkpoint) in [
        ("merge", RENEW, CHECKPOINT),
        (
            "expired_merge_observation",
            OBSERVE_RENEW,
            OBSERVE_CHECKPOINT,
        ),
    ] {
        let action = Uuid::new_v4();
        let token = Uuid::new_v4();
        let document = json!({"action_id":action,"workflow_id":Uuid::new_v4(),"project_alias":"homelab","kind":kind,
            "generation":i32::MAX,"token":token,"lease_until":"2026-12-06T00:00:00Z","request":{"observation_only":kind!="merge"}});
        let claim = || vec![Param::text("owner"), Param::text("publisher")];
        call(&db, CLAIM, claim(), Some(&document));
        let lease = store.claim("publisher").unwrap().unwrap();
        assert_eq!(lease.action_id, action.to_string());
        assert_eq!(lease.token, token.to_string());
        assert_eq!(lease.generation, i64::from(i32::MAX));
        let triple = || {
            vec![
                Param::Uuid(action),
                Param::Int4(i32::MAX),
                Param::Uuid(token),
            ]
        };
        call(&db, renew, triple(), Some(&json!(true)));
        assert_eq!(store.renew(&lease).unwrap(), true);
        let report = json!({"status":"pending","summary":"waiting for upstream","receipt":{"evidence":"observation"}});
        let mut params = triple();
        params.push(Param::Jsonb(report.clone()));
        let mut confirmed = report.clone();
        if kind == "expired_merge_observation" {
            confirmed["summary"] =
                json!("Execution expired; the original upstream write remains unconfirmed.");
        }
        call(&db, checkpoint, params.clone(), Some(&confirmed));
        assert_eq!(store.checkpoint(&lease, &report).unwrap(), confirmed);
        for absent in [
            None,
            Some(json!(null)),
            Some(json!(false)),
            Some(json!({"status":"pending"})),
        ] {
            call(&db, checkpoint, params.clone(), absent.as_ref());
            assert_eq!(
                store.checkpoint(&lease, &report),
                Err(DeliveryStoreError::Store(
                    "adapter protocol error: Unconfirmed delivery checkpoint".into()
                ))
            );
        }
        let changed = json!({"status":"main_changed","receipt":{"observed_main":"a".repeat(40),"merge_commit":"b".repeat(40)}});
        let mut bound = triple();
        bound.push(Param::Jsonb(changed.clone()));
        for summary in [
            "The previous writer lacked an upstream compare fence. Its submission requires independent settlement.",
            "Waiting for the protected observer to register the current upstream head.",
        ] {
            let pending = json!({"status":"pending","receipt":changed["receipt"],"summary":summary});
            if kind == "expired_merge_observation" {
                for _ in 0..2 {
                    call(&db, checkpoint, bound.clone(), Some(&pending));
                    assert_eq!(store.checkpoint(&lease,&changed).unwrap(), pending);
                }
            } else {
                call(&db, checkpoint, bound.clone(), Some(&pending));
                assert!(store.checkpoint(&lease,&changed).is_err());
            }
        }
        let foreign_pending =
            json!({"status":"pending","receipt":{"observed_main":"f".repeat(40)}});
        call(&db, checkpoint, bound, Some(&foreign_pending));
        assert!(store.checkpoint(&lease, &changed).is_err());
        if kind == "merge" {
            let mut mismatched = report.clone();
            mismatched["receipt"]["evidence"] = json!("other action");
            call(&db, checkpoint, params, Some(&mismatched));
            assert!(store.checkpoint(&lease, &report).is_err());
        }
        if kind == "expired_merge_observation" {
            let historical = json!({"status":"merged", "summary":"original commit accepted",
                "receipt":{"merge_commit":"c".repeat(40),"candidate_tree":"d".repeat(40),"expected_main":"b".repeat(40),"action":"first"}});
            let mut recovered = historical.clone();
            recovered["receipt"]["action"] = json!("replacement observation");
            let mut bound = triple();
            bound.push(Param::Jsonb(recovered.clone()));
            call(&db, checkpoint, bound.clone(), Some(&historical));
            assert_eq!(store.checkpoint(&lease, &recovered).unwrap(), historical);
            for key in ["merge_commit", "candidate_tree", "expected_main"] {
                let mut wrong = historical.clone();
                wrong["receipt"][key] = json!("f".repeat(40));
                call(&db, checkpoint, bound.clone(), Some(&wrong));
                assert!(store.checkpoint(&lease, &recovered).is_err());
            }
        }
        let before = db.acquisitions_ok();
        for generation in [-1, 0, 4_294_967_297, i64::MAX] {
            let mut invalid = lease.clone();
            invalid.generation = generation;
            let rejected = Err(DeliveryStoreError::Store(
                "Invalid delivery lease generation".into(),
            ));
            assert_eq!(store.renew(&invalid), rejected);
            assert_eq!(store.checkpoint(&invalid, &report), rejected);
        }
        assert_eq!(
            db.acquisitions_ok(),
            before,
            "invalid caller results acquired a database session"
        );
        let mut corrupt = document;
        corrupt["generation"] = json!(4_294_967_297_i64);
        call(&db, CLAIM, claim(), Some(&corrupt));
        assert_eq!(
            store.claim("publisher"),
            Err(DeliveryStoreError::Store(
                "adapter protocol error: Invalid delivery lease document".into()
            ))
        );
    }
    let transactions = db.transactions();
    assert!(transactions.iter().all(|tx| tx.statements == 3));
    assert_eq!(
        transactions
            .iter()
            .filter(|tx| tx.outcome == TransactionOutcome::Committed)
            .count(),
        11,
        "only validated claims, renewals, receipts, replayed deferrals and historical recovery may commit"
    );
    assert_eq!(
        transactions
            .iter()
            .filter(|tx| tx.outcome == TransactionOutcome::RolledBack)
            .count(),
        18,
        "incomplete, mismatched and foreign confirmations and corrupt claims must roll back"
    );
    db.verify_consumed().unwrap();
}
