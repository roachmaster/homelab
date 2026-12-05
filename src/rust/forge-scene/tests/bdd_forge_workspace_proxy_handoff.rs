//! Drive the registered proxy and PostgreSQL ledger with external I/O doubles.

use forge_core::{io_client::IoClient, task::Task};
use forge_postgres::{
    boot::{create_workspace_proxy, register_workspace_store_with},
    io_client::{
        DatabaseRow, FixtureColumn, Statement, StatementClient, StatementKind, StatementResult,
        TransactionBody, TransactionClient, TransactionMode,
    },
    AdapterError, Tx,
};
use forge_scene::bdd::{ensure, verify, Steps};
use forge_work_worker::workspace_sync::{
    Assignment, Conflict, JobError, JobOutcome, RepairLease, RepairObservation, Settlement,
    SyncAttempt, SyncError, SyncOutcome, SyncScope, Target, Turn,
};
use serde_json::Value;
use std::sync::{Arc, Mutex};
use tokio_postgres::types::{FromSqlOwned, IsNull, Type};
use uuid::Uuid;

const SQL_LATEST: &str = "SELECT jsonb_build_object('sequence',sequence,'revision',revision) FROM forge_agent.workspace_main_target WHERE owner_id=$1 AND project_alias=$2";
const SQL_LOCK: &str = "SELECT state FROM forge_agent.workspace_sync WHERE owner_id=$1 AND project_alias=$2 AND agent=$3 FOR UPDATE";
const SQL_ENROLL: &str = "INSERT INTO forge_agent.workspace_sync (owner_id,project_alias,agent,namespace,claim,state) VALUES ($1,$2,$3,$4,$5,$6) ON CONFLICT (owner_id,project_alias,agent) DO NOTHING";
const SQL_SAVE: &str = "UPDATE forge_agent.workspace_sync SET state=$4 WHERE owner_id=$1 AND project_alias=$2 AND agent=$3";

#[derive(Default)]
struct Database(
    Mutex<Option<Value>>,
    Mutex<Option<Target>>,
    Mutex<std::collections::BTreeMap<Uuid, Value>>,
    Mutex<Option<Value>>,
);

impl TransactionClient for Database {
    fn execute(
        &self,
        mode: TransactionMode,
        body: &mut TransactionBody<'_>,
    ) -> Result<(), AdapterError> {
        assert_eq!(mode, TransactionMode::Default);
        let mut saved = self.0.lock().unwrap();
        let mut transaction = Row {
            saved: saved.clone(),
            desired: self.1.lock().unwrap().clone(),
            locked: false,
            orders: self.2.lock().unwrap().clone(),
            observation: self.3.lock().unwrap().clone(),
        };
        body(&mut Tx::new(&mut transaction))?;
        *saved = transaction.saved;
        *self.2.lock().unwrap() = transaction.orders;
        Ok(())
    }
}

struct Row {
    desired: Option<Target>,
    saved: Option<Value>,
    locked: bool,
    orders: std::collections::BTreeMap<Uuid, Value>,
    observation: Option<Value>,
}

fn arg<T: FromSqlOwned>(request: &Statement<'_>, index: usize, kind: Type) -> T {
    let mut raw = Default::default();
    assert!(matches!(
        request.parameters[index]
            .to_sql_checked(&kind, &mut raw)
            .unwrap(),
        IsNull::No
    ));
    T::from_sql(&kind, &raw).unwrap()
}

impl StatementClient for Row {
    fn execute(&mut self, request: Statement<'_>) -> Result<StatementResult, AdapterError> {
        let assignment = assignment();
        assert_eq!(
            arg::<String>(&request, 0, Type::TEXT),
            assignment.scope.owner
        );
        assert_eq!(
            arg::<String>(&request, 1, Type::TEXT),
            assignment.scope.project
        );
        if request.sql == SQL_LATEST {
            assert_eq!(request.kind, StatementKind::OptionalRow);
            assert!(
                self.locked,
                "desired revision must be read after acquiring the workspace lock"
            );
            assert_eq!(request.parameters.len(), 2);
            let row = self.desired.as_ref().map(|target| {
                DatabaseRow::fixture(vec![FixtureColumn::new(
                    "jsonb_build_object",
                    Type::JSONB,
                    &serde_json::json!(target),
                )])
            });
            return Ok(StatementResult::OptionalRow(row));
        }
        assert_eq!(
            arg::<String>(&request, 2, Type::TEXT),
            assignment.scope.agent
        );
        match (request.sql, request.kind) {
            (
                "SELECT forge_agent.admit_workspace_job($1,$2,$3,$4,$5,$6,$7)",
                StatementKind::OptionalRow,
            ) => {
                let kind = arg::<String>(&request, 5, Type::TEXT);
                let lease = arg::<Uuid>(&request, 4, Type::UUID);
                let holder = arg::<Uuid>(&request, 3, Type::UUID);
                let main = arg::<String>(&request, 6, Type::TEXT);
                let state = self.saved.as_ref().unwrap();
                let writer = &state["writer"][&kind];
                assert_eq!(writer["holder"], holder.to_string());
                assert_eq!(writer["lease"], lease.to_string());
                assert_eq!(writer["target"]["revision"], main);
                let intent = serde_json::json!({"kind":kind,"assignment":state["assignment"],"main":main,"lease":lease,
                    "repair":if kind=="Repair" {state["repair"].clone()} else {Value::Null}});
                assert_eq!(
                    self.orders.entry(lease).or_insert_with(|| intent.clone()),
                    &intent
                );
                let mut receipt = self.observation.clone().unwrap_or_else(
                    || serde_json::json!({"job_uid":null,"pod_uid":null,"result":null}),
                );
                receipt["intent"] = intent;
                Ok(StatementResult::OptionalRow(Some(DatabaseRow::fixture(
                    vec![FixtureColumn::new(
                        "admit_workspace_job",
                        Type::JSONB,
                        &receipt,
                    )],
                ))))
            }
            (SQL_ENROLL, StatementKind::Execute) => {
                assert_eq!(arg::<String>(&request, 3, Type::TEXT), assignment.namespace);
                assert_eq!(arg::<String>(&request, 4, Type::TEXT), assignment.claim);
                let existed = self.saved.is_some();
                self.saved
                    .get_or_insert_with(|| arg(&request, 5, Type::JSONB));
                Ok(StatementResult::Affected(u64::from(!existed)))
            }
            (SQL_LOCK, StatementKind::OptionalRow) => {
                self.locked = true;
                let row = self.saved.as_ref().map(|value| {
                    DatabaseRow::fixture(vec![FixtureColumn::new("state", Type::JSONB, value)])
                });
                Ok(StatementResult::OptionalRow(row))
            }
            (SQL_SAVE, StatementKind::Execute) => {
                assert!(self.locked && self.saved.is_some());
                self.saved = Some(arg(&request, 3, Type::JSONB));
                Ok(StatementResult::Affected(1))
            }
            _ => panic!("unexpected workspace SQL: {}", request.sql),
        }
    }
}

fn assignment() -> Assignment {
    Assignment {
        scope: SyncScope {
            owner: "owner".into(),
            project: "homelab".into(),
            agent: "grok".into(),
        },
        namespace: "cicd".into(),
        claim: "grok-workspace".into(),
        branch: "feature/grok".into(),
    }
}

fn target(sequence: u64, value: &str) -> Target {
    Target {
        sequence,
        revision: value.repeat(40),
    }
}

#[derive(Clone, Default)]
struct SyncJobs(Arc<Mutex<Vec<SyncAttempt>>>);

impl IoClient for SyncJobs {
    type Request = SyncAttempt;
    type Response = JobOutcome;
    type Error = JobError;

    fn execute(&self, attempt: SyncAttempt) -> Result<JobOutcome, JobError> {
        let mut calls = self.0.lock().unwrap();
        calls.push(attempt.clone());
        if calls.len() == 1 {
            Err(JobError::Conflict(Conflict {
                main_revision: attempt.main_revision,
                feature_revision: "f".repeat(40),
                paths: vec!["src/work.rs".into()],
            }))
        } else {
            Ok(JobOutcome::Synced {
                main_revision: attempt.main_revision,
            })
        }
    }
}

#[derive(Clone, Default)]
struct RepairJobs(Arc<Mutex<Vec<RepairLease>>>, bool);

impl IoClient for RepairJobs {
    type Request = RepairLease;
    type Response = RepairObservation;
    type Error = String;

    fn execute(&self, lease: RepairLease) -> Result<RepairObservation, String> {
        assert_eq!(lease.assignment, assignment());
        assert_eq!(lease.repair.conflict.paths, ["src/work.rs"]);
        assert!(!lease.lease.is_nil());
        let mut observations = self.0.lock().unwrap();
        observations.push(lease.clone());
        match observations.len() {
            1 => Ok(RepairObservation::Pending),
            2 => {
                assert_eq!(
                    observations[0], observations[1],
                    "redelivery changed repair writer identity"
                );
                Ok(RepairObservation::Verified {
                    writer_lease: if self.1 { Uuid::nil() } else { lease.lease },
                    task_id: lease.repair.task_id,
                    main_revision: lease.repair.conflict.main_revision,
                })
            }
            _ => panic!("unexpected second repair"),
        }
    }
}

#[derive(Default)]
struct World {
    db: Arc<Database>,
    sync: SyncJobs,
    repair: RepairJobs,
    result: Option<Turn>,
    contender: Option<Turn>,
    feature_allowed: bool,
    error: Option<SyncError>,
}

impl World {
    fn run(&mut self, newer: bool) -> Result<(), String> {
        let holder = Uuid::from_u128(1);
        let feature = Uuid::from_u128(2);
        let (store, proxy) = create_workspace_proxy(
            register_workspace_store_with(assignment(), holder, self.db.clone())?,
            assignment(),
            self.sync.clone(),
            self.repair.clone(),
        )?;
        ensure(
            store.acquire_feature(feature)?,
            "feature writer was not granted",
        )?;
        *self.db.1.lock().unwrap() = Some(target(1, "a"));
        ensure(
            proxy.run(()).map_err(|e| e.to_string())? == Turn::Sync(SyncOutcome::Busy),
            "sync ignored the feature writer",
        )?;
        ensure(
            self.sync.0.lock().unwrap().is_empty(),
            "sync Job ran under a feature writer",
        )?;
        ensure(
            !store.release_feature(holder)? && store.release_feature(feature)?,
            "invalid checkpoint fencing",
        )?;
        let Turn::Sync(SyncOutcome::Settled(Settlement::RepairQueued { task_id })) =
            proxy.run(()).map_err(|e| e.to_string())?
        else {
            return Err("merge conflict did not queue a repair".into());
        };
        let Turn::RepairPending(lease) = proxy.run(()).map_err(|e| e.to_string())? else {
            return Err("repair was not dispatched".into());
        };
        ensure(
            lease.repair.task_id == task_id && lease.lease != task_id,
            "wrong task or writer lease",
        )?;
        let (_, contender) = create_workspace_proxy(
            register_workspace_store_with(assignment(), Uuid::from_u128(3), self.db.clone())?,
            assignment(),
            self.sync.clone(),
            self.repair.clone(),
        )?;
        self.contender = Some(contender.run(()).map_err(|e| e.to_string())?);
        if newer {
            *self.db.1.lock().unwrap() = Some(target(2, "b"));
        }
        match proxy.run(()) {
            Ok(turn) => self.result = Some(turn),
            Err(error) => {
                self.error = Some(error);
                self.feature_allowed = store.acquire_feature(feature)?;
                return Ok(());
            }
        }
        if newer {
            ensure(
                self.result == Some(Turn::RepairFinished { current: false }),
                "old repair qualified current main",
            )?;
            self.result = Some(proxy.run(()).map_err(|e| e.to_string())?);
        } else {
            ensure(
                proxy.run(()).map_err(|e| e.to_string())? == Turn::Sync(SyncOutcome::UpToDate),
                "completed repair ran again",
            )?;
        }
        self.feature_allowed = store.acquire_feature(feature)?;
        Ok(())
    }
}

#[test]
fn registered_workspace_proxy_exercises_durable_repair_handoff() {
    let steps = Steps::<World>::new()
        .given("feature work can retain the assigned PVC while a main update is recorded", |_, _| Ok(()))
        .given("a proxy can have an active repair when a newer main revision is recorded", |_, _| Ok(()))
        .given("a repair result can name a different writer lease for the same target", |world, _| {
            world.repair.1 = true;
            Ok(())
        })
        .when("the owner checkpoints and the proxy later observes a conflict and duplicate wakeups", |world, _| world.run(false))
        .when("the original repair stops after proving its own target", |world, _| world.run(true))
        .when("the proxy observes the mismatched proof", |world, _| world.run(false))
        .then("the proxy rejects the proof and keeps the feature writer blocked", |world, _| {
            ensure(
                matches!(world.error, Some(SyncError::Contract("repair proof differs from the recorded writer, task, or target")))
                    && world.contender == Some(Turn::Sync(SyncOutcome::Busy))
                    && world.result.is_none()
                    && !world.feature_allowed,
                "an unrelated Job cleared the workspace lease",
            )
        })
        .then("sync starts only after release and the assigned repair keeps one task and writer identity", |world, _| {
            ensure(world.sync.0.lock().unwrap().len() == 1 && world.repair.0.lock().unwrap().len() == 2, "unexpected Job observations")
        })
        .then("a competing proxy starts no second Job", |world, _| {
            ensure(world.contender == Some(Turn::Sync(SyncOutcome::Busy)), "competing proxy acquired the PVC")
        })
        .then("verified repair allows the next feature writer", |world, _| {
            ensure(world.result == Some(Turn::RepairFinished { current: true }) && world.feature_allowed, "repair did not clear its workspace hold")
        })
        .then("the next sync targets the newer revision and no duplicate repair starts", |world, _| {
            let sync = world.sync.0.lock().unwrap();
            ensure(sync.len() == 2 && sync[1].main_revision == "b".repeat(40) && world.repair.0.lock().unwrap().len() == 2
                && world.result == Some(Turn::Sync(SyncOutcome::Settled(Settlement::Complete))), "new target was skipped or repair ran again")
        });
    let report = verify(
        include_str!("../../forge-work-worker/features/workspace_proxy_handoff.feature"),
        &steps,
    )
    .unwrap();
    assert_eq!(report.scenarios, 3);
}

#[path = "workspace_handoff/installed.rs"]
mod installed;
