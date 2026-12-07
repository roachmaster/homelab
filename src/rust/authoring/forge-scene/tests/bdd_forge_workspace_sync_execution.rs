//! Drive the worker coordinator with strict store and Job I/O scripts.

use forge_core::{io_client::IoClient, task::Task};
use forge_scene::bdd::{ensure, verify, Steps};
use forge_work::worker::workspace_sync::{
    Acquire, Conflict, JobError, JobOutcome, Settlement, SyncAttempt, SyncError, SyncOutcome,
    SyncResult, SyncScope, SyncStoreRequest, SyncStoreResponse, WorkspaceSync,
};
use std::{cell::RefCell, collections::VecDeque};
use uuid::Uuid;

const FEATURE: &str =
    include_str!("../../../runtime/forge-work/worker/features/workspace_sync_execution.feature");
const MAIN: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const FEATURE_TIP: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

fn scope() -> SyncScope {
    SyncScope {
        owner: "fixture-owner".into(),
        project: "homelab".into(),
        agent: "grok".into(),
    }
}

fn attempt() -> SyncAttempt {
    SyncAttempt {
        scope: scope(),
        lease: Uuid::from_u128(1),
        main_revision: MAIN.into(),
    }
}

fn conflict(main: &str) -> Conflict {
    Conflict {
        feature_revision: FEATURE_TIP.into(),
        main_revision: main.into(),
        paths: vec!["src/worker.rs".into()],
    }
}

enum Exchange {
    Store(SyncStoreRequest, Result<SyncStoreResponse, String>),
    Job(SyncAttempt, Result<JobOutcome, JobError>),
}

#[derive(Default)]
struct World {
    exchanges: RefCell<VecDeque<Exchange>>,
    outcome: Option<Result<SyncOutcome, SyncError>>,
}

impl World {
    fn acquire(&self, response: Acquire) {
        self.exchanges.borrow_mut().push_back(Exchange::Store(
            SyncStoreRequest::Acquire(scope()),
            Ok(SyncStoreResponse::Acquired(response)),
        ));
    }

    fn job(&self, outcome: Result<JobOutcome, JobError>) {
        self.acquire(Acquire::Granted(attempt()));
        self.exchanges
            .borrow_mut()
            .push_back(Exchange::Job(attempt(), outcome));
    }

    fn settle(&self, result: SyncResult, response: Settlement) {
        self.exchanges.borrow_mut().push_back(Exchange::Store(
            SyncStoreRequest::Settle {
                attempt: attempt(),
                result,
            },
            Ok(SyncStoreResponse::Settled(response)),
        ));
    }

    fn expect_outcome(&self, expected: Result<SyncOutcome, SyncError>) -> Result<(), String> {
        ensure(
            self.exchanges.borrow().is_empty(),
            "expected I/O was skipped",
        )?;
        ensure(
            self.outcome.as_ref() == Some(&expected),
            format!("unexpected outcome: {:?}", self.outcome),
        )
    }
}

struct Store<'a>(&'a World);

impl IoClient for Store<'_> {
    type Request = SyncStoreRequest;
    type Response = SyncStoreResponse;
    type Error = String;

    fn execute(&self, request: SyncStoreRequest) -> Result<SyncStoreResponse, String> {
        let Some(Exchange::Store(expected, response)) = self.0.exchanges.borrow_mut().pop_front()
        else {
            panic!("unexpected store request: {request:?}");
        };
        assert_eq!(request, expected);
        response
    }
}

struct Job<'a>(&'a World);

impl IoClient for Job<'_> {
    type Request = SyncAttempt;
    type Response = JobOutcome;
    type Error = JobError;

    fn execute(&self, request: SyncAttempt) -> Result<JobOutcome, JobError> {
        let Some(Exchange::Job(expected, outcome)) = self.0.exchanges.borrow_mut().pop_front()
        else {
            panic!("unexpected Job request: {request:?}");
        };
        assert_eq!(request, expected);
        outcome
    }
}

#[test]
fn workspace_sync_drives_the_job_and_store_boundaries() {
    let repair = Settlement::RepairQueued {
        task_id: Uuid::from_u128(2),
    };
    let steps = Steps::<World>::new()
        .given(
            "the worker can observe a stopped Job with conflict evidence",
            {
                let repair = repair.clone();
                move |world, _| {
                    let evidence = conflict(MAIN);
                    world.job(Err(JobError::Conflict(evidence.clone())));
                    world.settle(SyncResult::Conflict(evidence), repair.clone());
                    Ok(())
                }
            },
        )
        .given(
            "the worker can observe a stopped Job with an operational failure",
            |world, _| {
                world.job(Err(JobError::Retryable("fetch failed".into())));
                world.settle(
                    SyncResult::Retry {
                        reason: "fetch failed".into(),
                    },
                    Settlement::RetryScheduled,
                );
                Ok(())
            },
        )
        .given(
            "the worker can lose contact with the Pod while it may still be writing",
            |world, _| {
                world.job(Err(JobError::Uncertain("Pod status unavailable".into())));
                Ok(())
            },
        )
        .given("the worker can observe an unfinished Job", |world, _| {
            world.job(Ok(JobOutcome::Pending));
            Ok(())
        })
        .given(
            "feature work can retain the workspace write lease",
            |world, _| {
                world.acquire(Acquire::Busy);
                Ok(())
            },
        )
        .given(
            "the worker can prove a clean sync whose target was superseded in the store",
            |world, _| {
                world.job(Ok(JobOutcome::Synced {
                    main_revision: MAIN.into(),
                }));
                world.settle(SyncResult::Synced, Settlement::Superseded);
                Ok(())
            },
        )
        .given(
            "the worker can report a conflict for an unrelated main revision",
            |world, _| {
                world.job(Err(JobError::Conflict(conflict(FEATURE_TIP))));
                Ok(())
            },
        )
        .given(
            "the worker can prove a clean sync for the acquired target",
            |world, _| {
                world.job(Ok(JobOutcome::Synced {
                    main_revision: MAIN.into(),
                }));
                world.settle(SyncResult::Synced, Settlement::Complete);
                Ok(())
            },
        )
        .given(
            "the store can be unavailable when the proxy requests the workspace lease",
            |world, _| {
                world.exchanges.borrow_mut().push_back(Exchange::Store(
                    SyncStoreRequest::Acquire(scope()),
                    Err("connection unavailable".into()),
                ));
                Ok(())
            },
        )
        .when("the proxy reconciles the wakeup", |world, _| {
            world.outcome = Some(WorkspaceSync::new(Store(world), Job(world)).run(scope()));
            Ok(())
        })
        .then(
            "the store receives the exact conflict in a single fenced settlement",
            move |world, _| world.expect_outcome(Ok(SyncOutcome::Settled(repair.clone()))),
        )
        .then(
            "the store receives a retry settlement and no conflict evidence",
            |world, _| world.expect_outcome(Ok(SyncOutcome::Settled(Settlement::RetryScheduled))),
        )
        .then(
            "the caller receives uncertainty without any settlement",
            |world, _| {
                world.expect_outcome(Err(SyncError::JobUncertain(
                    "Pod status unavailable".into(),
                )))
            },
        )
        .then("sync remains pending without any settlement", |world, _| {
            world.expect_outcome(Ok(SyncOutcome::Pending))
        })
        .then(
            "the coordinator defers without starting a Job or settling a result",
            |world, _| world.expect_outcome(Ok(SyncOutcome::Busy)),
        )
        .then(
            "the caller sees superseded and the older proof cannot complete the latest sync",
            |world, _| world.expect_outcome(Ok(SyncOutcome::Settled(Settlement::Superseded))),
        )
        .then(
            "the caller receives a contract error without creating a repair or releasing the lease",
            |world, _| {
                world.expect_outcome(Err(SyncError::Contract("invalid merge conflict evidence")))
            },
        )
        .then(
            "the store receives a completed sync and the caller sees success",
            |world, _| world.expect_outcome(Ok(SyncOutcome::Settled(Settlement::Complete))),
        )
        .then(
            "the caller sees a store error and no Job is started",
            |world, _| world.expect_outcome(Err(SyncError::Store("connection unavailable".into()))),
        );

    assert_eq!(
        verify(FEATURE, &steps)
            .unwrap_or_else(|error| panic!("{error}"))
            .scenarios,
        9
    );
}
