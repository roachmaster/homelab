//! Probes observe the last turn and recover after a failed store.

use super::super::*;
use std::{cell::Cell, thread};

struct Turns {
    calls: Cell<usize>,
    available: Cell<bool>,
}
impl Task for Turns {
    type Input = ();
    type Output = ();
    type Error = ();
    fn run(&self, _: ()) -> Result<(), ()> {
        self.calls.set(self.calls.get() + 1);
        self.available.get().then_some(()).ok_or(())
    }
}
#[test]
fn probes_observe_only_and_turns_recover_after_a_failed_store() {
    let turns = Turns {
        calls: Cell::new(0),
        available: Cell::new(true),
    };
    let mut health = CoordinatorHealth::default();
    let exchange = |health: &mut CoordinatorHealth, request: Request| {
        let (caller, listener) = UnixStream::pair().unwrap();
        thread::scope(|s| {
            let visitor = s.spawn(move || request.exchange(caller).unwrap());
            health.handle(listener, &turns).unwrap();
            visitor.join().unwrap()
        })
    };
    assert!(!exchange(&mut health, Request::Readiness));
    assert!(exchange(&mut health, Request::Turn));
    assert!(exchange(&mut health, Request::Readiness));
    let last = health.last_success.unwrap();
    assert!(health.ready_at(last + MAX_AGE - Duration::from_nanos(1)));
    assert!(!health.ready_at(last + MAX_AGE));
    turns.available.set(false);
    assert!(!exchange(&mut health, Request::Turn));
    assert!(!exchange(&mut health, Request::Readiness));
    for invalid in [b"TT".as_slice(), b"X", b""] {
        let (mut caller, listener) = UnixStream::pair().unwrap();
        caller.write_all(invalid).unwrap();
        caller.shutdown(Shutdown::Write).unwrap();
        health.handle(listener, &turns).unwrap();
        let mut reply = [0];
        caller.read_exact(&mut reply).unwrap();
        assert_eq!(&reply, b"D");
    }
    turns.available.set(true);
    assert!(exchange(&mut health, Request::Turn));
    assert_eq!(turns.calls.get(), 3);
}
