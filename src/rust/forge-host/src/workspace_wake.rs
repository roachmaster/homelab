//! Fixed local protocol between the proxy, its coordinator and Pod readiness.
//! Only a turn can change work state. A probe observes the last turn.
use forge_core::task::Task;
use std::{
    io::{self, Read, Write},
    net::Shutdown,
    os::unix::net::UnixStream,
    path::Path,
    time::{Duration, Instant},
};

pub const SOCKET: &str = "/run/forge-coordinator/turn.sock";
const MAX_AGE: Duration = Duration::from_secs(45);

#[derive(Clone, Copy)]
pub enum Request {
    Turn,
    Readiness,
}

impl Request {
    pub fn send(self, path: &Path) -> io::Result<bool> {
        self.exchange(UnixStream::connect(path)?)
    }
    fn exchange(self, mut stream: UnixStream) -> io::Result<bool> {
        let (command, wait) = match self {
            Self::Turn => (b'T', MAX_AGE),
            Self::Readiness => (b'P', Duration::from_secs(1)),
        };
        stream.set_write_timeout(Some(Duration::from_secs(1)))?;
        stream.set_read_timeout(Some(wait))?;
        stream.write_all(&[command])?;
        stream.shutdown(Shutdown::Write)?;
        let mut reply = [0];
        stream.read_exact(&mut reply)?;
        Ok(reply == *b"K")
    }
}

#[derive(Default)]
pub struct CoordinatorHealth {
    last_success: Option<Instant>,
}

impl CoordinatorHealth {
    /// A lost response can be safely replayed by the proxy. Durable lease admission
    /// and settlement remain in the injected coordinator's transaction.
    pub fn handle(
        &mut self,
        mut stream: UnixStream,
        proxy: &impl Task<Input = ()>,
    ) -> io::Result<()> {
        stream.set_read_timeout(Some(Duration::from_secs(1)))?;
        stream.set_write_timeout(Some(Duration::from_secs(1)))?;
        let mut bytes = Vec::with_capacity(2);
        let complete = (&mut stream).take(2).read_to_end(&mut bytes).is_ok();
        let accepted = match (complete, bytes.as_slice()) {
            (true, b"T") => {
                let ok = proxy.run(()).is_ok();
                self.last_success = ok.then(Instant::now);
                ok
            }
            (true, b"P") => self.ready_at(Instant::now()),
            _ => false,
        };
        stream.write_all(if accepted { b"K" } else { b"D" })
    }
    fn ready_at(&self, now: Instant) -> bool {
        self.last_success
            .and_then(|last| now.checked_duration_since(last))
            .is_some_and(|age| age < MAX_AGE)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
}
