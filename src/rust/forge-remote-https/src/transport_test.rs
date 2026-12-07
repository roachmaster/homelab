use super::check_completed_deadline;
use forge_remote::{now_unix_ms, RemoteError};
use std::time::{Duration, Instant};
#[test]
fn completed_decode_cannot_accept_an_expired_monotonic_or_wire_budget() {
    let future = now_unix_ms().unwrap() + 60_000;
    assert_eq!(
        check_completed_deadline(Instant::now() - Duration::from_millis(1), future),
        Err(RemoteError::Deadline {
            may_have_executed: true
        })
    );
    assert_eq!(
        check_completed_deadline(Instant::now() + Duration::from_secs(1), 1),
        Err(RemoteError::Deadline {
            may_have_executed: true
        })
    );
    assert_eq!(
        check_completed_deadline(Instant::now() + Duration::from_secs(1), future),
        Ok(())
    );
}
