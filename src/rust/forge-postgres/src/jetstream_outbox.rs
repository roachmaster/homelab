//! Scoped PostgreSQL implementation of the JetStream outbox port.

use crate::boot::DatabaseSessionFactory;
use crate::io_client::DatabaseRow;
use crate::{AdapterError, DatabaseSession, PgConfig};
use forge_core::{io_client::IoClient, provider::Factory};
use forge_work::event_delivery::{
    DeliveryError, DeliveryEvent, DeliveryKind, OutboxRequest, OutboxResponse,
    DELIVERY_SCHEMA_VERSION, MAX_BATCH,
};
use std::sync::Mutex;
use uuid::Uuid;

/// The session identity fences publication receipts across independent relays.
/// A reconnect keeps the identity so it can retry its own pending reservations.
pub struct PgOutbox {
    factory: DatabaseSessionFactory,
    session: Mutex<Option<DatabaseSession>>,
    relay_session: Uuid,
}

impl PgOutbox {
    pub fn new(config: PgConfig) -> Self {
        Self::with_sessions(DatabaseSessionFactory::new(config))
    }

    pub fn with_sessions(factory: DatabaseSessionFactory) -> Self {
        Self {
            factory,
            session: Mutex::new(None),
            relay_session: Uuid::new_v4(),
        }
    }

    fn with_session<T>(
        &self,
        operation: impl FnOnce(&mut DatabaseSession) -> Result<T, AdapterError>,
    ) -> Result<T, DeliveryError> {
        let mut slot = self
            .session
            .lock()
            .map_err(|_| DeliveryError::Store("relay database session lock poisoned".into()))?;
        if slot.is_none() {
            *slot = Some(self.factory.create().map_err(store_error)?);
        }
        let result = operation(slot.as_mut().expect("session was connected"));
        if result.is_err() {
            // A closed or interrupted connection must not survive the next tick.
            *slot = None;
        }
        result.map_err(store_error)
    }
}

impl IoClient for PgOutbox {
    type Request = OutboxRequest;
    type Response = OutboxResponse;
    type Error = DeliveryError;

    fn execute(&self, request: OutboxRequest) -> Result<OutboxResponse, DeliveryError> {
        match request {
            OutboxRequest::Pending { limit } => {
                if !(1..=MAX_BATCH).contains(&limit) {
                    return Err(DeliveryError::Store("invalid relay batch size".into()));
                }
                let limit = limit as i32;
                let rows = self.with_session(|db| {
                    db.query_rows(
                        "SELECT * FROM forge_event_relay_api.pending($1,$2)",
                        &[&self.relay_session, &limit],
                    )
                })?;
                rows.iter()
                    .map(decode_pending)
                    .collect::<Result<Vec<_>, _>>()
                    .map(OutboxResponse::Pending)
            }
            OutboxRequest::Confirm { event_id, receipt } => {
                let sequence = i64::try_from(receipt.sequence).map_err(|_| {
                    DeliveryError::Store("publication sequence is out of range".into())
                })?;
                let accepted = self.with_session(|db| {
                    db.call_bool(
                        "SELECT forge_event_relay_api.confirm($1,$2,$3,$4)",
                        &[&self.relay_session, &event_id, &receipt.stream, &sequence],
                    )
                })?;
                if !accepted {
                    return Err(DeliveryError::Store(
                        "publication receipt did not match a reserved event".into(),
                    ));
                }
                Ok(OutboxResponse::Confirmed)
            }
        }
    }
}

fn store_error(error: AdapterError) -> DeliveryError {
    DeliveryError::Store(error.to_string())
}

fn decode_pending(row: &DatabaseRow) -> Result<DeliveryEvent, DeliveryError> {
    let invalid = || DeliveryError::Store("invalid pending JetStream event".into());
    let try_decode = || {
        let event_id = row.try_get("event_id")?;
        let shape: (
            Option<Uuid>,
            Option<String>,
            Option<String>,
            Option<Vec<String>>,
        ) = (
            row.try_get("task_id")?,
            row.try_get("profile")?,
            row.try_get("release_version")?,
            row.try_get("release_roles")?,
        );
        let kind = match shape {
            (Some(task_id), Some(profile), None, None) => {
                DeliveryKind::TaskDispatch { task_id, profile }
            }
            (None, None, Some(version), Some(roles)) => {
                DeliveryKind::ReleaseReady { version, roles }
            }
            _ => return Ok(None),
        };
        Ok::<_, crate::io_client::ColumnError>(Some(DeliveryEvent {
            schema_version: DELIVERY_SCHEMA_VERSION,
            event_id,
            kind,
        }))
    };
    let event = try_decode().map_err(|_| invalid())?.ok_or_else(invalid)?;
    event.validate()?;
    Ok(event)
}

#[cfg(test)]
mod tests {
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
            forge_work_worker::policy::policy_digest(forge_work_worker::policy::POLICY_ID).unwrap();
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
}
