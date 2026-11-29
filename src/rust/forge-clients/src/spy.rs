//! Non-invasive `IoClient` decorator that records every invocation's
//! monotonic sequence number, request, cloned/snapshotted outcome, and
//! elapsed duration while transparently delegating to an inner `IoClient`.
//!
//! Compiled unconditionally with each client feature (not gated behind
//! `test-doubles`) so staging, diagnostic, or test configurations can attach a
//! spy at boot time via `FacadeConfig`.

use forge_core::io_client::IoClient;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Single observed `IoClient::execute` call recorded by [`SpyRecorder`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpyEntry<Req, Res, Err> {
    pub seq: u64,
    pub request: Req,
    pub outcome: Result<Res, Err>,
    pub elapsed: Duration,
}

/// Thread-safe shared log of `IoClient` invocations observed by one or more [`SpyIoClient`] handles.
#[derive(Debug)]
pub struct SpyRecorder<Req, Res, Err> {
    next_seq: Arc<AtomicU64>,
    entries: Arc<Mutex<Vec<SpyEntry<Req, Res, Err>>>>,
}

impl<Req, Res, Err> Clone for SpyRecorder<Req, Res, Err> {
    fn clone(&self) -> Self {
        Self {
            next_seq: Arc::clone(&self.next_seq),
            entries: Arc::clone(&self.entries),
        }
    }
}

impl<Req, Res, Err> Default for SpyRecorder<Req, Res, Err> {
    fn default() -> Self {
        Self::new()
    }
}

impl<Req, Res, Err> SpyRecorder<Req, Res, Err> {
    /// Construct an empty recorder starting at sequence `1`.
    pub fn new() -> Self {
        Self {
            next_seq: Arc::new(AtomicU64::new(1)),
            entries: Arc::new(Mutex::new(Vec::new())),
        }
    }

    pub(crate) fn record(&self, request: Req, outcome: Result<Res, Err>, elapsed: Duration) {
        let seq = self.next_seq.fetch_add(1, Ordering::Relaxed);
        let entry = SpyEntry {
            seq,
            request,
            outcome,
            elapsed,
        };
        self.entries
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .push(entry);
    }

    /// Return a snapshot of all recorded entries in invocation order.
    pub fn entries(&self) -> Vec<SpyEntry<Req, Res, Err>>
    where
        Req: Clone,
        Res: Clone,
        Err: Clone,
    {
        self.entries
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .clone()
    }

    /// Return the number of recorded entries.
    pub fn len(&self) -> usize {
        self.entries
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .len()
    }

    /// Return `true` when no invocations have been recorded yet.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Clear all recorded entries without resetting the monotonic sequence counter.
    pub fn clear(&self) {
        self.entries
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .clear();
    }
}

/// Transparent `IoClient` decorator recording `{ seq, request, outcome, elapsed }`.
#[derive(Debug)]
pub struct SpyIoClient<C: IoClient, ErrOut = <C as IoClient>::Error> {
    inner: C,
    recorder: SpyRecorder<C::Request, C::Response, ErrOut>,
    snapshot_err: fn(&C::Error) -> ErrOut,
}

impl<C: IoClient + Clone, ErrOut> Clone for SpyIoClient<C, ErrOut> {
    fn clone(&self) -> Self {
        Self {
            inner: self.inner.clone(),
            recorder: self.recorder.clone(),
            snapshot_err: self.snapshot_err,
        }
    }
}

impl<C> SpyIoClient<C, C::Error>
where
    C: IoClient,
    C::Error: Clone,
{
    /// Wrap an inner `IoClient` whose error implements `Clone`, storing exact errors verbatim.
    pub fn new(inner: C, recorder: SpyRecorder<C::Request, C::Response, C::Error>) -> Self {
        Self {
            inner,
            recorder,
            snapshot_err: Clone::clone,
        }
    }
}

impl<C: IoClient, ErrOut> SpyIoClient<C, ErrOut> {
    /// Wrap an inner `IoClient` with an explicit error snapshot function
    /// (used when `C::Error` does not implement `Clone`, such as `std::io::Error` wrappers).
    pub fn with_error_snapshot(
        inner: C,
        recorder: SpyRecorder<C::Request, C::Response, ErrOut>,
        snapshot_err: fn(&C::Error) -> ErrOut,
    ) -> Self {
        Self {
            inner,
            recorder,
            snapshot_err,
        }
    }

    /// Inspect the shared recorder handle attached to this spy.
    pub fn recorder(&self) -> &SpyRecorder<C::Request, C::Response, ErrOut> {
        &self.recorder
    }

    /// Inspect the wrapped inner `IoClient`.
    pub fn inner(&self) -> &C {
        &self.inner
    }
}

impl<C, ErrOut> IoClient for SpyIoClient<C, ErrOut>
where
    C: IoClient,
    C::Request: Clone,
    C::Response: Clone,
{
    type Request = C::Request;
    type Response = C::Response;
    type Error = C::Error;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        let recorded_req = request.clone();
        let started = Instant::now();
        let result = self.inner.execute(request);
        let elapsed = started.elapsed();
        let outcome = match &result {
            Ok(response) => Ok(response.clone()),
            Err(err) => Err((self.snapshot_err)(err)),
        };
        self.recorder.record(recorded_req, outcome, elapsed);
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    #[derive(Clone)]
    struct StubIo {
        responses: Arc<Mutex<VecDeque<Result<&'static str, &'static str>>>>,
    }

    impl IoClient for StubIo {
        type Request = String;
        type Response = &'static str;
        type Error = &'static str;

        fn execute(&self, _request: Self::Request) -> Result<Self::Response, Self::Error> {
            self.responses
                .lock()
                .unwrap()
                .pop_front()
                .expect("scripted stub response")
        }
    }

    #[test]
    fn records_sequence_request_outcome_and_elapsed_for_ok_and_err() {
        let stub = StubIo {
            responses: Arc::new(Mutex::new(VecDeque::from([Ok("ok-1"), Err("boom-2")]))),
        };
        let recorder = SpyRecorder::new();
        let spy = SpyIoClient::new(stub, recorder.clone());

        assert!(recorder.is_empty());
        assert_eq!(spy.execute("first".into()), Ok("ok-1"));
        assert_eq!(spy.execute("second".into()), Err("boom-2"));

        let entries = recorder.entries();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].seq, 1);
        assert_eq!(entries[0].request, "first");
        assert_eq!(entries[0].outcome, Ok("ok-1"));
        assert_eq!(entries[1].seq, 2);
        assert_eq!(entries[1].request, "second");
        assert_eq!(entries[1].outcome, Err("boom-2"));
        assert!(entries[0].elapsed < Duration::from_secs(5));
        assert!(entries[1].elapsed < Duration::from_secs(5));

        recorder.clear();
        assert_eq!(recorder.len(), 0);
    }
}
