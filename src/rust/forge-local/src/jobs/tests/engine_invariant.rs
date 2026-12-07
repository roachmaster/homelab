use super::super::*;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Instant;

fn handle() -> JobsHandle {
    JobsHandle::new(
        JobsConfig::local("test"),
        Rc::new(AllowLocal),
        Rc::new(CounterProgram),
        Rc::new(MonotonicClock),
    )
}
fn submit(handle: &JobsHandle) -> JobId {
    let JobOutput::Submitted(receipt) = handle
        .execute(
            &LocalPrincipal::new("a").unwrap(),
            JobCommand::Submit {
                key: IntentKey::new("key").unwrap(),
                total: 2,
            },
        )
        .unwrap()
    else {
        panic!("receipt")
    };
    receipt.id
}
#[test]
fn sequence_exhaustion_never_wraps_or_admits() {
    let h = handle();
    h.inner.engine.borrow_mut().next = u64::MAX;
    assert_eq!(
        h.execute(
            &LocalPrincipal::new("a").unwrap(),
            JobCommand::Submit {
                key: IntentKey::new("key").unwrap(),
                total: 2
            }
        ),
        Err(JobError::IdsExhausted)
    );
    assert!(h.inner.engine.borrow().records.is_empty());
}
#[test]
fn revision_exhaustion_poisoning_is_not_success() {
    let h = handle();
    let id = submit(&h);
    h.inner
        .engine
        .borrow_mut()
        .records
        .get_mut(&id.sequence)
        .unwrap()
        .snapshot
        .revision = u64::MAX;
    assert_eq!(
        h.execute(
            &LocalPrincipal::new("a").unwrap(),
            JobCommand::Cancel { id }
        ),
        Err(JobError::IdsExhausted)
    );
    assert_eq!(
        h.execute(&LocalPrincipal::new("a").unwrap(), JobCommand::List),
        Err(JobError::Unavailable)
    );
}
#[derive(Clone)]
struct Probe {
    slot: Rc<RefCell<Option<JobsHandle>>>,
    calls: Rc<Cell<usize>>,
    now: Instant,
}
impl Probe {
    fn check(&self) {
        if let Some(handle) = self.slot.borrow().as_ref() {
            assert!(
                handle.inner.engine.try_borrow_mut().is_ok(),
                "callback saw a borrowed engine"
            );
            self.calls.set(self.calls.get() + 1);
        }
    }
}
impl JobsPolicy for Probe {
    fn authorize(&self, _: &LocalPrincipal, _: JobAction) -> Result<(), PolicyFailure> {
        self.check();
        Ok(())
    }
}
impl JobsClock for Probe {
    fn now(&self) -> Instant {
        self.check();
        self.now
    }
}
impl JobProgram for Probe {
    fn prepare(&self, _: u64) -> Result<Box<dyn JobStepper>, PrepareError> {
        self.check();
        Ok(Box::new(ProbeStep(self.clone())))
    }
}
struct ProbeStep(Probe);
impl JobStepper for ProbeStep {
    fn step(&mut self, _: StepContext) -> StepResult {
        self.0.check();
        StepResult::Succeeded { value: 2 }
    }
}
impl Drop for ProbeStep {
    fn drop(&mut self) {
        self.0.check();
    }
}
#[test]
fn policy_clock_preparation_step_and_custom_drop_run_without_engine_borrows() {
    let slot = Rc::new(RefCell::new(None));
    let calls = Rc::new(Cell::new(0));
    let probe = Rc::new(Probe {
        slot: slot.clone(),
        calls: calls.clone(),
        now: Instant::now(),
    });
    let h = JobsHandle::new(
        JobsConfig::local("probe"),
        probe.clone(),
        probe.clone(),
        probe,
    );
    *slot.borrow_mut() = Some(h.clone());
    let id = submit(&h);
    h.execute(&LocalPrincipal::new("a").unwrap(), JobCommand::Step { id })
        .unwrap();
    assert!(calls.get() >= 8);
    *slot.borrow_mut() = None;
}
