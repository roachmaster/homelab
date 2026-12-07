use super::super::*;
use super::fixtures::*;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;

#[test]
fn worker_switches_model_after_cooldown_and_retries_an_identical_ambiguous_publication() {
    let shutdown = StopFlag::new();
    let stop = shutdown.clone();
    let now = Arc::new(AtomicU64::new(0));
    let advance = now.clone();
    let store = ScriptedStore::new([
        StoreStep::Next(models(), Some(NEXT_MODEL)),
        StoreStep::Advertise(FIRST_MODEL, false, Ok(())),
        StoreStep::Next(vec![MAIL_MODEL, FIRST_MODEL], None),
        StoreStep::Wait(Box::new(move || {
            advance.store(MODEL_RETRY_SECONDS as u64, Ordering::SeqCst)
        })),
        StoreStep::Next(models(), Some(NEXT_MODEL)),
        StoreStep::Advertise(NEXT_MODEL, true, Ok(())),
        StoreStep::Claim(NEXT_MODEL, Some(Box::new(job(NEXT_MODEL)))),
        StoreStep::Publish(
            published_answer(),
            Err(WorkerError::store(500, "sql_error", "[08006] disconnected")),
        ),
        StoreStep::Publish(published_answer(), Ok(())),
        StoreStep::Next(models(), Some(NEXT_MODEL)),
        StoreStep::Advertise(NEXT_MODEL, true, Ok(())),
        StoreStep::Claim(NEXT_MODEL, None),
        StoreStep::Wait(Box::new(move || stop.set())),
    ]);
    let adapter = Arc::new(ScriptedModel::new([
        ModelStep::Ready(Ok(Some(FIRST_MODEL.into()))),
        ModelStep::Load(NEXT_MODEL, Err(ModelError::new(502, "forge_unavailable"))),
        ModelStep::Ready(Ok(None)),
        ModelStep::Ready(Ok(Some("unsupported-model".into()))),
        ModelStep::Load(NEXT_MODEL, Ok(())),
        ModelStep::Generate(NEXT_MODEL, request(NEXT_MODEL), true, Ok(answer())),
        ModelStep::Ready(Ok(Some(NEXT_MODEL.into()))),
    ]));
    let mut worker = ForgeGpuWorker::new(Box::new(store.clone()), adapter.clone());
    worker.clock = Arc::new(move || now.load(Ordering::SeqCst) as f64);

    worker.run_forever(&shutdown);

    assert!(shutdown.is_set());
    store.assert_complete();
    adapter.assert_complete();
}

#[test]
fn worker_withdraws_advertisement_when_runtime_readiness_is_lost() {
    let shutdown = StopFlag::new();
    let stop = shutdown.clone();
    let store = ScriptedStore::new([
        StoreStep::Next(models(), None),
        StoreStep::Advertise(FIRST_MODEL, true, Ok(())),
        StoreStep::Wait(Box::new(|| {})),
        StoreStep::Advertise(FIRST_MODEL, false, Ok(())),
        StoreStep::Next(models(), None),
        StoreStep::Wait(Box::new(move || stop.set())),
    ]);
    let adapter = Arc::new(ScriptedModel::new([
        ModelStep::Ready(Ok(Some(FIRST_MODEL.into()))),
        ModelStep::Ready(Err(ModelError::new(502, "forge_unavailable"))),
    ]));

    ForgeGpuWorker::new(Box::new(store.clone()), adapter.clone()).run_forever(&shutdown);

    store.assert_complete();
    adapter.assert_complete();
}

#[test]
fn worker_publishes_model_error_under_the_claimed_attempt_and_does_not_retry_a_conflict() {
    let failure = WorkerError::outcome_conflict();
    let store = ScriptedStore::new([StoreStep::Publish(
        json!({"error": "output_budget_exhausted"}),
        Err(failure.clone()),
    )]);
    let adapter = Arc::new(ScriptedModel::new([ModelStep::Generate(
        FIRST_MODEL,
        request(FIRST_MODEL),
        true,
        Err(ModelError::new(422, "output_budget_exhausted")),
    )]));
    let mut worker = ForgeGpuWorker::new(Box::new(store.clone()), adapter.clone());

    assert_eq!(
        worker.process(job(FIRST_MODEL), &StopFlag::new()),
        Err(failure)
    );

    store.assert_complete();
    adapter.assert_complete();
}

#[test]
fn worker_stops_ambiguous_publication_after_one_retry() {
    let disconnected = WorkerError::store(503, "unavailable", "proxy disconnected");
    let store = ScriptedStore::new([
        StoreStep::Publish(published_answer(), Err(disconnected.clone())),
        StoreStep::Publish(published_answer(), Err(disconnected.clone())),
    ]);
    let adapter = Arc::new(ScriptedModel::new([ModelStep::Generate(
        FIRST_MODEL,
        request(FIRST_MODEL),
        true,
        Ok(answer()),
    )]));
    let mut worker = ForgeGpuWorker::new(Box::new(store.clone()), adapter.clone());

    assert_eq!(
        worker.process(job(FIRST_MODEL), &StopFlag::new()),
        Err(disconnected)
    );

    store.assert_complete();
    adapter.assert_complete();
}

#[test]
fn worker_interrupts_and_joins_inference_on_lost_lease_or_renewal_failure() {
    let store_error = WorkerError::access_denied();
    for (renewal, expected) in [
        (Ok(false), Ok(())),
        (Err(store_error.clone()), Err(store_error.clone())),
    ] {
        let (start, started) = mpsc::channel();
        let (interrupt, interrupted) = mpsc::channel();
        let store = ScriptedStore::new([StoreStep::Renew(Some(started), renewal)]);
        let adapter = Arc::new(ScriptedModel::new([ModelStep::Suspend(
            FIRST_MODEL,
            start,
            interrupted,
        )]));
        *lock(&adapter.interrupt) = Some(interrupt);
        let mut worker = ForgeGpuWorker::new(Box::new(store.clone()), adapter.clone());
        worker.renew_interval = Duration::ZERO;

        assert_eq!(worker.process(job(FIRST_MODEL), &StopFlag::new()), expected);

        store.assert_complete();
        adapter.assert_complete();
        assert!(adapter.exited_after_stop.load(Ordering::SeqCst));
    }
}

#[test]
fn worker_refreshes_readiness_on_renewal_then_stops_if_advertisement_fails() {
    let (start, started) = mpsc::channel();
    let (interrupt, interrupted) = mpsc::channel();
    let failure = WorkerError::store(503, "unavailable", "readiness store unavailable");
    let store = ScriptedStore::new([
        StoreStep::Renew(Some(started), Ok(true)),
        StoreStep::Advertise(FIRST_MODEL, true, Err(failure.clone())),
    ]);
    let adapter = Arc::new(ScriptedModel::new([ModelStep::Suspend(
        FIRST_MODEL,
        start,
        interrupted,
    )]));
    *lock(&adapter.interrupt) = Some(interrupt);
    let mut worker = ForgeGpuWorker::new(Box::new(store.clone()), adapter.clone());
    worker.renew_interval = Duration::ZERO;

    assert_eq!(
        worker.process(job(FIRST_MODEL), &StopFlag::new()),
        Err(failure)
    );

    store.assert_complete();
    adapter.assert_complete();
    assert!(adapter.exited_after_stop.load(Ordering::SeqCst));
}
