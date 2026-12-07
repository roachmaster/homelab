//! The Jenkins wait loop honors injected wakeups, cancellation, and disconnects.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use forge_ci_common::store::JenkinsListener;

use crate::error::AdapterError;
use crate::io_client::{Wake, WakeProvider, WakeSubscription};
use crate::manager::PgCiEventListener;

struct SelectedWakeups {
    wakes: Vec<Wake>,
    stop: Arc<AtomicBool>,
}

struct SelectedSubscription {
    wakes: VecDeque<Wake>,
    stop: Arc<AtomicBool>,
}

impl WakeProvider for SelectedWakeups {
    fn subscribe(&self) -> Result<Box<dyn WakeSubscription>, AdapterError> {
        Ok(Box::new(SelectedSubscription {
            wakes: self.wakes.iter().copied().collect(),
            stop: self.stop.clone(),
        }))
    }
}

impl WakeSubscription for SelectedSubscription {
    fn wait(&mut self, timeout: Duration) -> Wake {
        assert!(!timeout.is_zero());
        assert!(timeout <= Duration::from_millis(250));
        let next = self.wakes.pop_front().expect("unexpected wait");
        if next == Wake::Timeout {
            self.stop.store(true, Ordering::Relaxed);
        }
        next
    }
}

#[test]
fn stop_and_zero_duration_leave_pending_notifications_untouched() {
    let stop = Arc::new(AtomicBool::new(true));
    let mut listener = PgCiEventListener::subscribe(&SelectedWakeups {
        wakes: vec![Wake::Signal, Wake::Disconnected],
        stop: stop.clone(),
    })
    .unwrap();
    assert!(!listener.wait_for_signal(1.0, Some(&stop)));
    stop.store(false, Ordering::Relaxed);
    assert!(!listener.wait_for_signal(0.0, Some(&stop)));
    assert!(listener.wait_for_signal(1.0, Some(&stop)));
    assert!(!listener.wait_for_signal(1.0, Some(&stop)));
}

#[test]
fn cancellation_after_a_wait_slice_stops_before_the_next_signal() {
    let stop = Arc::new(AtomicBool::new(false));
    let mut listener = PgCiEventListener::subscribe(&SelectedWakeups {
        wakes: vec![Wake::Timeout, Wake::Signal],
        stop: stop.clone(),
    })
    .unwrap();
    assert!(!listener.wait_for_signal(1.0, Some(&stop)));
    assert!(stop.swap(false, Ordering::Relaxed));
    assert!(listener.wait_for_signal(1.0, Some(&stop)));
}
