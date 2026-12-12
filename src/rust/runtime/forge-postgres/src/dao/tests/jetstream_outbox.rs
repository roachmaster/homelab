//! Disposable PostgreSQL checks for JetStream outbox reservations and receipts.

use super::*;
use crate::pg_fixture::{pg16_available, DisposablePostgresCluster};
use crate::worker::{AdvertisedProfile, AdvertisedProject, PgTaskClaim, WorkerApi};
use crate::PgSession;
use forge_work::event_delivery::{
    consumer::{ClaimDisposition, ClaimTask},
    PublishReceipt, RELEASE_STREAM, TASK_STREAM,
};
use serde_json::{json, Value};

fn config(cluster: &DisposablePostgresCluster, role: &str, owner: &str) -> PgConfig {
    let mut config = PgConfig::new(owner);
    config.host = cluster.root.to_string_lossy().into_owned();
    config.user = role.into();
    config
}

fn create_task(db: &mut PgSession, owner: &str) -> (Uuid, Uuid) {
    create_task_with_profile(
        db,
        owner,
        "muse-db-primary",
        json!({
            "version": 2, "backend": "muse", "model": "external-runner",
            "resource_profile": "forge-external-db-v1", "mode": "plan",
            "generation_token_limit": null, "policy_digest": "a".repeat(64),
        }),
    )
}

fn create_task_with_profile(
    db: &mut PgSession,
    owner: &str,
    profile: &str,
    recipe: Value,
) -> (Uuid, Uuid) {
    let task = Uuid::new_v4();
    let event = Uuid::new_v4();
    db.in_tx(|tx| {
        tx.execute_count(
            "INSERT INTO forge_agent.coding_tasks
                (owner_id,project_alias,id,idempotency_key,intent_digest,base_revision,mode,agent_profile,
                 title,prompt,acceptance_criteria,pinned_recipe,recipe_digest,status,revision,review_required)
             VALUES ($1,'homelab',$2,$3,repeat('a',64),repeat('b',40),'plan',$4,
                 'Fixture','Fixture prompt','Fixture acceptance',$5,repeat('a',64),'queued',1,false)",
            &[&owner, &task, &task.to_string(), &profile, &recipe],
        )?;
        tx.execute_count(
            "INSERT INTO forge_agent.coding_events(owner_id,project_alias,task_id,sequence,event_kind,payload,event_id)
             VALUES ($1,'homelab',$2,1,'queued','{}'::jsonb,$3)",
            &[&owner, &task, &event],
        )?;
        Ok(())
    })
    .expect("commit fixture task and original event");
    (task, event)
}

#[test]
fn committed_capture_and_receipt_fencing_use_postgresql() {
    if !pg16_available() {
        return;
    }
    let cluster = DisposablePostgresCluster::start().expect("start isolated PostgreSQL");
    let mut admin = PgSession::connect(config(&cluster, "postgres", "fixture")).unwrap();
    let relay = PgOutbox::new(config(&cluster, "forge_event_relay", "fixture"));
    let replacement = PgOutbox::new(config(&cluster, "forge_event_relay", "fixture"));
    let pending = OutboxRequest::Pending { limit: 1 };
    let empty = OutboxResponse::Pending(vec![]);

    create_task(&mut admin, "fixture");
    assert!(relay.execute(pending.clone()).is_err());
    admin
        .execute_count(
            "INSERT INTO forge_agent.jetstream_relay_owners(owner_id) VALUES ('fixture')",
            &[],
        )
        .unwrap();
    assert_eq!(relay.execute(pending.clone()).unwrap(), empty);
    create_task(&mut admin, "another-owner");

    let (task_id, event_id) = create_task(&mut admin, "fixture");
    let expected = OutboxResponse::Pending(vec![DeliveryEvent {
        schema_version: DELIVERY_SCHEMA_VERSION,
        event_id,
        kind: DeliveryKind::TaskDispatch {
            task_id,
            profile: "muse-db-primary".into(),
        },
    }]);
    assert_eq!(relay.execute(pending.clone()).unwrap(), expected);
    assert_eq!(replacement.execute(pending.clone()).unwrap(), empty);

    let confirmation = |stream: &str, sequence| OutboxRequest::Confirm {
        event_id,
        receipt: PublishReceipt {
            stream: stream.into(),
            sequence,
        },
    };
    assert!(relay.execute(confirmation(RELEASE_STREAM, 1)).is_err());
    assert_eq!(relay.execute(pending.clone()).unwrap(), expected);
    admin
        .execute_count(
            "UPDATE forge_agent.jetstream_outbox SET reserved_until=clock_timestamp() WHERE event_id=$1",
            &[&event_id],
        )
        .unwrap();
    assert_eq!(replacement.execute(pending.clone()).unwrap(), expected);
    assert!(relay.execute(confirmation(TASK_STREAM, 1)).is_err());
    for _ in 0..2 {
        assert_eq!(
            replacement.execute(confirmation(TASK_STREAM, 2)).unwrap(),
            OutboxResponse::Confirmed
        );
    }
    assert!(replacement.execute(confirmation(TASK_STREAM, 1)).is_err());
    assert_eq!(replacement.execute(pending.clone()).unwrap(), empty);

    let mut restricted =
        PgSession::connect(config(&cluster, "forge_event_relay", "fixture")).unwrap();
    assert!(restricted
        .query_rows("SELECT * FROM forge_agent.jetstream_outbox", &[])
        .is_err());
    assert!(restricted
        .query_rows("SELECT * FROM forge_agent.coding_events", &[])
        .is_err());

    admin
        .execute_count(
            "UPDATE forge_agent.coding_tasks SET status='failed',revision=2 WHERE id=$1",
            &[&task_id],
        )
        .unwrap();
    let resumed = Uuid::new_v4();
    for commit in [false, true] {
        let result = admin.in_tx(|tx| {
            tx.execute_count(
                "UPDATE forge_agent.coding_tasks SET status='queued',revision=3 WHERE id=$1",
                &[&task_id],
            )?;
            tx.execute_count(
                "INSERT INTO forge_agent.coding_events
                    (owner_id,project_alias,task_id,sequence,event_kind,payload,event_id)
                 VALUES ('fixture','homelab',$1,2,'resumed','{}'::jsonb,$2)",
                &[&task_id, &resumed],
            )?;
            if commit {
                Ok(())
            } else {
                Err(AdapterError::Protocol("fixture rollback".into()))
            }
        });
        assert_eq!(result.is_ok(), commit);
        if !commit {
            assert_eq!(replacement.execute(pending.clone()).unwrap(), empty);
        }
    }
    assert_eq!(
        replacement.execute(pending).unwrap(),
        OutboxResponse::Pending(vec![DeliveryEvent {
            schema_version: DELIVERY_SCHEMA_VERSION,
            event_id: resumed,
            kind: DeliveryKind::TaskDispatch {
                task_id,
                profile: "muse-db-primary".into(),
            },
        }])
    );
}

#[test]
fn jetstream_claim_leases_only_the_task_addressed_by_the_event() {
    if !pg16_available() {
        return;
    }
    let cluster = DisposablePostgresCluster::start().expect("start isolated PostgreSQL");
    let mut admin = PgSession::connect(config(&cluster, "postgres", "fixture")).unwrap();
    admin
        .execute_count(
            "INSERT INTO forge_agent.jetstream_relay_owners(owner_id) VALUES ('fixture')",
            &[],
        )
        .unwrap();
    admin
        .execute_count(
            "INSERT INTO forge_agent.coding_worker_grants
            (worker_role,owner_id,project_alias,agent_profile,mode)
         VALUES ('forge_coding_worker','fixture','homelab','codex-primary','plan')",
            &[],
        )
        .unwrap();
    let policy_digest =
        forge_work::worker::policy::policy_digest(forge_work::worker::policy::POLICY_ID).unwrap();
    let recipe = json!({
        "version": 2, "backend": "codex", "model": "gpt-5",
        "resource_profile": "forge-coding-v10", "mode": "plan",
        "generation_token_limit": null, "policy_digest": policy_digest,
    });
    let profile = "codex-primary";
    let profiles = [profile.to_owned()];
    let (older_task, older_event) =
        create_task_with_profile(&mut admin, "fixture", profile, recipe.clone());
    let (task_id, event_id) = create_task_with_profile(&mut admin, "fixture", profile, recipe);
    let resumed_event = Uuid::new_v4();
    admin
        .execute_count(
            "INSERT INTO forge_agent.coding_events
             (owner_id,project_alias,task_id,sequence,event_kind,payload,event_id)
         VALUES ('fixture','homelab',$1,2,'resumed','{}'::jsonb,$2)",
            &[&task_id, &resumed_event],
        )
        .unwrap();

    let worker_id = "jetstream-fixture";
    let incarnation = Uuid::new_v4();
    let mut worker = WorkerApi::new(
        PgSession::connect(config(&cluster, "forge_coding_worker", "fixture")).unwrap(),
    );
    worker
        .advertise(
            worker_id,
            incarnation,
            &[AdvertisedProject {
                alias: "homelab".into(),
                base_revision: Some("b".repeat(40)),
            }],
            &[AdvertisedProfile {
                alias: profile.into(),
                backend: "codex".into(),
                model: "gpt-5".into(),
                modes: vec!["plan".into()],
            }],
            &policy_digest,
        )
        .unwrap();

    let adapter = PgTaskClaim::new(&mut worker, worker_id, incarnation, &profiles);
    let request = |event_id| ClaimTask {
        event_id,
        task_id,
        profile: profile.to_owned(),
    };
    let audit = |db: &mut PgSession| {
        db.call_json(
            "SELECT jsonb_agg(to_jsonb(e) ORDER BY e.event_id)
         FROM forge_agent.coding_events e WHERE e.owner_id='fixture'",
            &[],
        )
        .unwrap()
        .unwrap()
    };
    let history = audit(&mut admin);
    admin.execute_count(
        "UPDATE forge_agent.jetstream_outbox SET published_at=clock_timestamp()-interval '31 days',
         stream_sequence=1 WHERE event_id IN ($1,$2)", &[&event_id, &older_event],
    ).unwrap();
    let relay = PgOutbox::new(config(&cluster, "forge_event_relay", "fixture"));
    for expected in [1, 0] {
        assert_eq!(
            relay
                .execute(OutboxRequest::PruneConfirmed { limit: 1 })
                .unwrap(),
            OutboxResponse::Pruned(expected)
        );
    }
    for (stream, sequence, matches) in [
        (TASK_STREAM, 1, true),
        (TASK_STREAM, 2, false),
        (RELEASE_STREAM, 1, false),
    ] {
        let result = relay.execute(OutboxRequest::Confirm {
            event_id,
            receipt: PublishReceipt {
                stream: stream.into(),
                sequence,
            },
        });
        assert_eq!(result.is_ok(), matches);
    }
    assert_eq!(history, audit(&mut admin));
    for (id, remaining) in [
        (event_id, false),
        (older_event, true),
        (resumed_event, true),
    ] {
        assert_eq!(
            admin
                .call_bool(
                    "SELECT EXISTS (SELECT FROM forge_agent.jetstream_outbox WHERE event_id=$1)",
                    &[&id]
                )
                .unwrap(),
            remaining
        );
    }
    let mut wrong_profile = request(event_id);
    wrong_profile.profile = "muse-db-primary".into();
    assert!(adapter.execute(wrong_profile).is_err());
    assert!(adapter.execute(request(older_event)).is_err());
    assert_eq!(
        adapter.execute(request(event_id)).unwrap(),
        ClaimDisposition::Resolved { task_id },
    );
    let ClaimDisposition::Acquired {
        task_id: claimed,
        lease,
    } = adapter
        .execute(request(resumed_event))
        .expect("lease exact notified task")
    else {
        panic!("expected an acquired lease for the current dispatch");
    };
    assert_eq!(claimed, task_id);
    assert_eq!(lease.task_id, task_id.to_string());
    assert_eq!(
        adapter.execute(request(resumed_event)).unwrap(),
        ClaimDisposition::Resolved { task_id },
    );
    assert_eq!(
        admin
            .call_scalar::<i64>(
                "SELECT count(*) FROM forge_agent.coding_attempts WHERE task_id=$1",
                &[&task_id],
            )
            .unwrap(),
        Some(1),
    );
    assert_eq!(
        worker
            .claim(worker_id, incarnation, &profiles)
            .unwrap()
            .unwrap()
            .task_id,
        older_task.to_string(),
    );
}

/// A broker's stream sequence may be reused, and a duplicate outside its window
/// may carry a new sequence. Only exact scoped publication evidence can link an alert.
#[test]
fn max_delivery_links_only_a_confirmed_owner_event_and_survives_lost_ack() {
    use crate::jetstream_outbox::PgDeliveryAlerts;
    use forge_work::event_delivery::max_delivery::{DeliveryDiagnostic, MaxDelivery};
    if !pg16_available() {
        return;
    }
    let cluster = DisposablePostgresCluster::start().unwrap();
    let mut admin = PgSession::connect(config(&cluster, "postgres", "fixture")).unwrap();
    admin
        .execute_count(
            "INSERT INTO forge_agent.jetstream_relay_owners VALUES('fixture'),('other')",
            &[],
        )
        .unwrap();
    let (task, event) = create_task(&mut admin, "fixture");
    let (_, other) = create_task(&mut admin, "other");
    let relay = PgOutbox::new(config(&cluster, "forge_event_relay", "fixture"));
    let store = PgDeliveryAlerts(PgOutbox::new(config(
        &cluster,
        "forge_event_relay",
        "fixture",
    )));
    let diagnostic = |id: &str, seq, event| DeliveryDiagnostic {
        advisory: MaxDelivery {
            advisory_id: id.into(),
            pool: "muse-db-primary".into(),
            sequence: seq,
            deliveries: 8,
        },
        event,
    };
    let record = |id: &str, seq, event| store.execute(diagnostic(id, seq, event));
    assert!(store.check_ready().is_ok());
    record("early", 1, Some(event)).unwrap();
    record("unknown", 33, None).unwrap();
    record("foreign", 37, None).unwrap();
    record("foreign", 37, Some(other)).unwrap();
    assert!(admin.call_bool("SELECT count(*)=3 AND count(owner_id)=0 AND count(event_id)=0 FROM forge_agent.task_delivery_alerts",&[]).unwrap());
    assert!(
        matches!(relay.execute(OutboxRequest::Pending{limit:8}),Ok(OutboxResponse::Pending(events)) if events.len()==1)
    );
    assert_eq!(
        relay
            .execute(OutboxRequest::Confirm {
                event_id: event,
                receipt: PublishReceipt {
                    stream: TASK_STREAM.into(),
                    sequence: 1
                }
            })
            .unwrap(),
        OutboxResponse::Confirmed
    );
    assert!(admin.call_bool("SELECT event_id=$1 AND owner_id='fixture' FROM forge_agent.task_delivery_alerts WHERE advisory_id='early'",&[&event]).unwrap(), "later confirmation links the alert before advisory replay");
    record("early", 1, Some(event)).unwrap();
    record("early", 1, None).unwrap();
    let foreign_store = PgDeliveryAlerts(PgOutbox::new(config(
        &cluster,
        "forge_event_relay",
        "other",
    )));
    assert!(foreign_store
        .execute(diagnostic("early", 1, Some(event)))
        .is_err());
    assert!(record("early", 1, Some(other)).is_err());
    assert!(record("early", 2, Some(event)).is_err());
    record("duplicate-window", 2, Some(event)).unwrap();
    assert!(admin.call_bool("SELECT count(*)=1 FROM forge_agent.task_delivery_alerts WHERE event_id=$1 AND owner_id='fixture' AND stream_sequence=1",&[&event]).unwrap());
    let mut reader =
        PgSession::connect(config(&cluster, "forge_coding_reconciler", "fixture")).unwrap();
    let inspect =
        "SELECT count(*) FROM forge_coding_reconciler_api.task_delivery_alerts WHERE task_id=$1";
    assert_eq!(
        reader.call_scalar::<i64>(inspect, &[&task]).unwrap(),
        Some(0)
    );
    admin
        .execute_count(
            "INSERT INTO forge_agent.delivery_projects(owner_id, project_alias, repository) VALUES('fixture','homelab','fixture/homelab')",
            &[],
        )
        .unwrap();
    admin.execute_count("INSERT INTO forge_agent.delivery_capability_grants VALUES('forge_coding_reconciler','fixture','homelab','observe',true)",&[]).unwrap();
    assert_eq!(
        reader.call_scalar::<i64>(inspect, &[&task]).unwrap(),
        Some(1)
    );
    assert!(reader
        .query_rows("SELECT * FROM forge_agent.task_delivery_alerts", &[])
        .is_err());
    assert!(admin
        .call_bool(
            "SELECT count(*)=1 FROM forge_agent.coding_events WHERE task_id=$1",
            &[&task]
        )
        .unwrap());
}

/// Both sessions start without an association. A concurrent replay must never
/// report success for two different broker message IDs on the same diagnostic.
#[test]
fn concurrent_advisory_replay_accepts_only_one_original_event_id() {
    use crate::jetstream_outbox::PgDeliveryAlerts;
    use forge_work::event_delivery::max_delivery::{DeliveryDiagnostic, MaxDelivery};
    use std::sync::Barrier;
    if !pg16_available() {
        return;
    }
    let cluster = DisposablePostgresCluster::start().unwrap();
    let mut admin = PgSession::connect(config(&cluster, "postgres", "fixture")).unwrap();
    admin
        .execute_count(
            "INSERT INTO forge_agent.jetstream_relay_owners VALUES('fixture')",
            &[],
        )
        .unwrap();
    let sql = config(&cluster, "forge_event_relay", "fixture");
    let diagnostic = |event| DeliveryDiagnostic {
        advisory: MaxDelivery {
            advisory_id: "racing".into(),
            pool: "muse-db-primary".into(),
            sequence: 49,
            deliveries: 2,
        },
        event,
    };
    PgDeliveryAlerts(PgOutbox::new(sql.clone()))
        .execute(diagnostic(None))
        .unwrap();
    let barrier = Barrier::new(2);
    let replay = |event| {
        let store = PgDeliveryAlerts(PgOutbox::new(sql.clone()));
        barrier.wait();
        (event, store.execute(diagnostic(Some(event))).is_ok())
    };
    let (a, b) = std::thread::scope(|scope| {
        let first = scope.spawn(|| replay(Uuid::new_v4()));
        let second = scope.spawn(|| replay(Uuid::new_v4()));
        (first.join().unwrap(), second.join().unwrap())
    });
    assert_ne!(a.1, b.1);
    let winner = if a.1 { a.0 } else { b.0 };
    assert!(admin.call_bool("SELECT observed_event=$1 AND owner_id IS NULL AND event_id IS NULL FROM forge_agent.task_delivery_alerts WHERE advisory_id='racing'",&[&winner]).unwrap());
}
