//! Drive the registered proxy and PostgreSQL ledger with external I/O doubles.

use forge_core::{io_client::IoClient, task::Task};
use forge_postgres::{
    boot::{create_workspace_proxy, register_workspace_store_with},
    io_client::workspace_fixture::{assignment, WorkspaceDatabase as Database},
};
use forge_scene::bdd::{ensure, verify, Steps};
use forge_work::worker::workspace_sync::{
    Conflict, JobError, JobOutcome, RepairLease, RepairObservation, Settlement, SyncAttempt,
    SyncError, SyncOutcome, Target, Turn,
};
use std::sync::{Arc, Mutex};
use uuid::Uuid;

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
        self.db.desire(target(1, "a"));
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
            self.db.desire(target(2, "b"));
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
        include_str!("../../../runtime/forge-work/worker/features/workspace_proxy_handoff.feature"),
        &steps,
    )
    .unwrap();
    assert_eq!(report.scenarios, 3);
}

#[path = "workspace_handoff/installed.rs"]
mod installed;

#[path = "workspace_handoff/pod_observations.rs"]
mod pod_observations;
