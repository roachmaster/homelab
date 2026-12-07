use super::*;
use forge_clients::process::{ProcessHandle, StreamSpawnRequest};
use std::collections::VecDeque;
use std::sync::Mutex;

#[derive(Clone)]
struct ManualClock {
    now: Arc<Mutex<Instant>>,
    sleeps: Arc<Mutex<Vec<Duration>>>,
}

impl Default for ManualClock {
    fn default() -> Self {
        Self {
            now: Arc::new(Mutex::new(Instant::now())),
            sleeps: Arc::new(Mutex::new(Vec::new())),
        }
    }
}

impl ManualClock {
    fn advance(&self, elapsed: Duration) {
        *self.now.lock().unwrap() += elapsed;
    }
}

impl RunnerClock for ManualClock {
    fn now(&self) -> Instant {
        *self.now.lock().unwrap()
    }

    fn sleep(&self, duration: Duration) {
        self.sleeps.lock().unwrap().push(duration);
        self.advance(duration);
    }
}

struct ControlledPump {
    memory: MemoryProcessSession,
    clock: ManualClock,
    controls: Arc<PumpControls>,
}

#[derive(Default)]
struct PumpControls {
    read_delays: Mutex<VecDeque<Duration>>,
    reaps: Mutex<Vec<(Duration, Duration)>>,
    wait_for_termination: bool,
    refuse_reaping: bool,
    progress: Option<(PathBuf, ProgressRecords)>,
}

#[derive(Clone, Copy)]
enum ProgressRecords {
    Valid,
    Malformed,
}

impl ProcessSessionOps for ControlledPump {
    fn spawn(&self, request: StreamSpawnRequest) -> Result<Box<dyn ProcessHandle>, ProcessError> {
        if let Some((root, records)) = &self.controls.progress {
            match records {
                ProgressRecords::Valid => {
                    crate::worker::progress::write_report(root, "plan", "First planned effect")
                        .unwrap();
                    crate::worker::progress::write_report(root, "progress", "Fixture finished")
                        .unwrap();
                }
                ProgressRecords::Malformed => {
                    std::fs::write(root.join("000001.json"), b"{invalid").unwrap();
                }
            }
        }
        Ok(Box::new(ControlledHandle {
            inner: self.memory.spawn(request)?,
            clock: self.clock.clone(),
            controls: self.controls.clone(),
            reaped: false,
        }))
    }
}

struct ControlledHandle {
    inner: Box<dyn ProcessHandle>,
    clock: ManualClock,
    controls: Arc<PumpControls>,
    reaped: bool,
}

impl ProcessHandle for ControlledHandle {
    fn pid(&self) -> u32 {
        panic!("the runner must supervise the owned unit");
    }

    fn write_stdin(&mut self, _: &[u8]) -> Result<(), ProcessError> {
        panic!("the streaming runner must use its piped writer");
    }

    fn take_stdin(&mut self) -> Option<Box<dyn Write + Send>> {
        self.inner.take_stdin()
    }

    fn close_stdin(&mut self) {
        panic!("the runner owns the extracted writer");
    }

    fn try_recv(&mut self) -> Option<(StreamKind, StreamEvent)> {
        // Each scripted frame arrives in its own pump iteration.
        None
    }

    fn recv_timeout(&mut self, timeout: Duration) -> Option<(StreamKind, StreamEvent)> {
        assert_eq!(timeout, Duration::from_millis(200));
        if let Some(elapsed) = self.controls.read_delays.lock().unwrap().pop_front() {
            self.clock.advance(elapsed);
        }
        let event = self.inner.recv_timeout(timeout);
        assert!(event.is_some(), "runner polled past the scripted stream");
        event
    }

    fn try_wait(&mut self) -> Result<Option<ExitStatus>, ProcessError> {
        if self.controls.wait_for_termination && !self.reaped {
            Ok(None)
        } else {
            self.inner.try_wait()
        }
    }

    fn wait_timeout(&mut self, _: Duration) -> Result<ExitStatus, ProcessError> {
        panic!("the streaming runner must use the controlled poll loop");
    }

    fn terminate_and_reap(
        &mut self,
        grace: Duration,
        kill_wait: Duration,
    ) -> Result<bool, ProcessError> {
        self.controls.reaps.lock().unwrap().push((grace, kill_wait));
        if self.controls.refuse_reaping {
            Ok(false)
        } else {
            self.reaped = self.inner.terminate_and_reap(grace, kill_wait)?;
            Ok(self.reaped)
        }
    }
}

fn install_pump(
    f: &Fixture,
    runner: &mut CommandRunnerProvider,
    controls: PumpControls,
) -> (ManualClock, Arc<PumpControls>) {
    let clock = ManualClock::default();
    let controls = Arc::new(controls);
    runner.clock = Box::new(clock.clone());
    runner.process_sessions = Box::new(ControlledPump {
        memory: f.process.clone(),
        clock: clock.clone(),
        controls: controls.clone(),
    });
    (clock, controls)
}

#[test]
fn cancellation_after_launch_stops_the_scope_and_discards_the_result() {
    let f = Fixture::new();
    let mut runner = f.runner(true, true);
    runner.prepare().unwrap();
    let (_, probe) = install_pump(&f, &mut runner, PumpControls::default());
    f.emit(StreamKind::Stdout, complete(WARM), 0);
    let stop = StopFlag::new();
    let requested = stop.clone();
    let callbacks = RunCallbacks {
        report_activity: Some(Box::new(move || requested.set())),
        ..Default::default()
    };

    let outcome = f.run(&mut runner, callbacks, &stop);
    assert_eq!(outcome.status, "cancelled");
    assert!(outcome.text.is_empty());
    assert!(outcome.stop_proof.scope_stopped);
    assert_eq!(f.process.recorded_spawns().len(), 1);
    let calls = f.calls.borrow();
    assert_eq!(calls.sessions, ["prepare", "select", "invalidate"]);
    assert!(calls.remembered.is_empty());
    assert_eq!(calls.stops, [f.lease.unit_name.as_str(); 2]);
    assert_eq!(
        *probe.reaps.lock().unwrap(),
        [(Duration::from_secs(2), Duration::from_secs(2))]
    );
}

#[test]
fn deadline_hints_extend_the_attempt_only_to_its_outer_bound() {
    let max_wall = crate::worker::policy::policy_document(crate::worker::policy::POLICY_ID)
        ["max_wall_seconds"]
        .as_u64()
        .unwrap();
    let outer = crate::worker::cli_argv::EXTENDED_WALL_BOUND_SECONDS as u64;
    for (elapsed, expected) in [(max_wall + 16, "awaiting_review"), (outer + 16, "failed")] {
        let f = Fixture::new();
        let mut runner = f.runner(true, false);
        runner.prepare().unwrap();
        let (clock, probe) = install_pump(
            &f,
            &mut runner,
            PumpControls {
                read_delays: Mutex::new(VecDeque::from([Duration::from_secs(elapsed)])),
                ..Default::default()
            },
        );
        f.emit(StreamKind::Stdout, complete(NEW), 0);
        let start = clock.now();
        let outcome = f.run(
            &mut runner,
            RunCallbacks {
                deadline_hint: Some(Box::new(move || Some((outer * 2) as f64))),
                ..Default::default()
            },
            &StopFlag::new(),
        );
        assert_eq!(
            clock.now().duration_since(start),
            Duration::from_secs(elapsed)
        );
        assert_eq!(outcome.status, expected);
        assert!(outcome.stop_proof.scope_stopped);
        assert_eq!(probe.reaps.lock().unwrap().len(), 1);
        if expected == "failed" {
            assert!(outcome.text.is_empty());
            assert!(outcome.summary.contains("wall-time resource bound"));
            assert_eq!(f.calls.borrow().stops.len(), 2);
        } else {
            assert_eq!(outcome.text, "observable result");
            assert_eq!(f.calls.borrow().stops.len(), 1);
        }
    }
}

#[test]
fn post_output_wait_is_bounded_and_cleanup_uncertainty_fails_closed() {
    for (delay_exit, refuse_reaping, expected) in
        [(true, false, "failed"), (false, true, "needs_reconcile")]
    {
        let f = Fixture::new();
        let mut runner = f.runner(true, false);
        runner.prepare().unwrap();
        let (clock, probe) = install_pump(
            &f,
            &mut runner,
            PumpControls {
                wait_for_termination: delay_exit,
                refuse_reaping,
                ..Default::default()
            },
        );
        f.emit(StreamKind::Stdout, complete(NEW), 0);
        let start = clock.now();
        let outcome = f.run(&mut runner, RunCallbacks::default(), &StopFlag::new());
        assert_eq!(outcome.status, expected);
        assert!(outcome.text.is_empty());
        assert!(outcome.stop_proof.scope_stopped);
        assert_eq!(f.process.recorded_spawns().len(), 1);
        let bounds = probe.reaps.lock().unwrap();
        assert!(!bounds.is_empty());
        assert!(bounds
            .iter()
            .all(|pair| *pair == (Duration::from_secs(2), Duration::from_secs(2))));
        if delay_exit {
            assert_eq!(clock.now().duration_since(start), Duration::from_secs(15));
            assert!(outcome
                .summary
                .contains("launcher did not exit within its bound"));
            assert_eq!(bounds.len(), 1);
        } else {
            assert!(clock.sleeps.lock().unwrap().is_empty());
            assert!(outcome.summary.contains("stop could not be verified"));
        }
    }
}

fn provision_test_progress(
    scratch: &Path,
) -> Result<PathBuf, crate::worker::progress::ProgressFailure> {
    let directory = scratch.join("progress");
    mkdir_700(&directory).map_err(|_| crate::worker::progress::ProgressFailure::Invalid)?;
    Ok(directory)
}

#[test]
fn progress_must_be_valid_and_persist_before_a_result_is_reviewable() {
    for (records, persist, expected, summary, report_count) in [
        (
            Some(ProgressRecords::Valid),
            true,
            "awaiting_review",
            "explicit review acceptance",
            2,
        ),
        (
            Some(ProgressRecords::Valid),
            false,
            "needs_reconcile",
            "progress persistence is uncertain",
            1,
        ),
        (
            Some(ProgressRecords::Malformed),
            true,
            "failed",
            "reports were malformed",
            0,
        ),
        (None, true, "failed", "without a persisted public plan", 0),
    ] {
        let f = Fixture::new();
        let mut runner = f.runner(true, false);
        runner.prepare().unwrap();
        runner.provision_progress = provision_test_progress;
        let (_, probe) = install_pump(
            &f,
            &mut runner,
            PumpControls {
                progress: records.map(|records| {
                    (
                        f.config
                            .state_root
                            .join("attempts")
                            .join(ATTEMPT)
                            .join("progress"),
                        records,
                    )
                }),
                ..Default::default()
            },
        );
        let reports = Rc::new(RefCell::new(Vec::new()));
        let callbacks = RunCallbacks {
            report_progress: Some(Box::new({
                let reports = reports.clone();
                move |sequence, kind, detail| {
                    reports
                        .borrow_mut()
                        .push((sequence, kind.to_string(), detail.to_string()));
                    if persist {
                        Ok(())
                    } else {
                        Err(())
                    }
                }
            })),
            ..Default::default()
        };
        f.emit(StreamKind::Stdout, complete(NEW), 0);
        let outcome = f.run(&mut runner, callbacks, &StopFlag::new());
        assert_eq!(outcome.status, expected);
        assert!(outcome.summary.contains(summary), "{:?}", outcome.summary);
        assert_eq!(reports.borrow().len(), report_count);
        if report_count > 0 {
            let values = reports.borrow();
            assert_eq!(values[0], (1, "plan".into(), "First planned effect".into()));
            if report_count == 2 {
                assert_eq!(values[1], (2, "progress".into(), "Fixture finished".into()));
            }
        }
        assert_eq!(outcome.text.is_empty(), expected != "awaiting_review");
        assert!(outcome.stop_proof.scope_stopped);
        assert_eq!(probe.reaps.lock().unwrap().len(), 1);
    }
}

#[test]
fn changed_workspace_prevents_retry_of_a_stale_conversation() {
    let f = Fixture::new();
    let mut runner = f.runner(true, true);
    runner.prepare().unwrap();
    f.emit(
        StreamKind::Stdout,
        b"{\"type\":\"error\",\"message\":\"thread not found\"}\n".to_vec(),
        1,
    );
    let source_path = f.workspace.path.join("source.txt");
    let outcome = f.run(
        &mut runner,
        RunCallbacks {
            report_activity: Some(Box::new(move || {
                std::fs::write(&source_path, "changed during launch").unwrap()
            })),
            ..Default::default()
        },
        &StopFlag::new(),
    );
    assert_eq!(outcome.status, "failed");
    assert!(!outcome.fresh_session);
    assert_eq!(f.process.recorded_spawns().len(), 1);
    assert_eq!(f.calls.borrow().stops, [f.lease.unit_name.as_str()]);
}

#[test]
fn cancellation_in_the_final_output_batch_cannot_return_a_reviewable_result() {
    for (scope_stopped, expected) in [(true, "cancelled"), (false, "needs_reconcile")] {
        let f = Fixture::new();
        let mut runner = f.runner(scope_stopped, true);
        runner.prepare().unwrap();
        // MemoryProcessSession drains the final result and both EOFs in
        // one batch. Cancellation can arrive during its activity callback.
        f.emit(StreamKind::Stdout, complete(WARM), 0);
        let stop = StopFlag::new();
        let requested = stop.clone();
        let callbacks = RunCallbacks {
            report_activity: Some(Box::new(move || requested.set())),
            ..Default::default()
        };
        let outcome = f.run(&mut runner, callbacks, &stop);
        assert_eq!(outcome.status, expected);
        assert_eq!(outcome.stop_proof.scope_stopped, scope_stopped);
        assert!(outcome.text.is_empty());
        assert!(f.calls.borrow().remembered.is_empty());
        assert_eq!(f.process.recorded_spawns().len(), 1);
    }
}

#[test]
fn signaled_cancellation_reports_cancelled_instead_of_launcher_timeout() {
    let f = Fixture::new();
    let mut runner = f.runner(true, true);
    runner.prepare().unwrap();
    let (_, probe) = install_pump(&f, &mut runner, PumpControls::default());
    f.process.push_session(
        vec![
            (
                StreamKind::Stdout,
                StreamEvent::Chunk(b"{\"type\":\"turn.started\"}\n".to_vec()),
            ),
            (StreamKind::Stdout, StreamEvent::Eof),
            (StreamKind::Stderr, StreamEvent::Eof),
        ],
        ExitStatus::Signaled(15),
    );
    let stop = StopFlag::new();
    let requested = stop.clone();
    let callbacks = RunCallbacks {
        report_activity: Some(Box::new(move || requested.set())),
        ..Default::default()
    };

    let outcome = f.run(&mut runner, callbacks, &stop);
    assert_eq!(outcome.status, "cancelled");
    assert_eq!(
        outcome.summary,
        "Agent scope stopped after an interruption request."
    );
    assert!(outcome.text.is_empty());
    assert!(outcome.stop_proof.scope_stopped);
    assert_eq!(f.process.recorded_spawns().len(), 1);
    let calls = f.calls.borrow();
    assert_eq!(calls.sessions, ["prepare", "select", "invalidate"]);
    assert!(calls.remembered.is_empty());
    assert_eq!(calls.stops, [f.lease.unit_name.as_str(); 2]);
    assert_eq!(
        *probe.reaps.lock().unwrap(),
        [(Duration::from_secs(2), Duration::from_secs(2))]
    );
}

#[test]
fn signal_exit_does_not_retry_a_stale_conversation() {
    let f = Fixture::new();
    let mut runner = f.runner(true, true);
    runner.prepare().unwrap();
    f.process.push_session(
        vec![
            (
                StreamKind::Stdout,
                StreamEvent::Chunk(
                    b"{\"type\":\"error\",\"message\":\"thread not found\"}\n".to_vec(),
                ),
            ),
            (StreamKind::Stdout, StreamEvent::Eof),
            (StreamKind::Stderr, StreamEvent::Eof),
        ],
        ExitStatus::Signaled(15),
    );

    let outcome = f.run(&mut runner, RunCallbacks::default(), &StopFlag::new());
    assert_eq!(outcome.status, "failed");
    assert!(!outcome.fresh_session);
    assert!(outcome.stop_proof.scope_stopped);
    assert_eq!(f.process.recorded_spawns().len(), 1);
    assert_eq!(f.calls.borrow().stops, [f.lease.unit_name.as_str()]);
}
