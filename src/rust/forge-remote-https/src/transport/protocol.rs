//! Shared HTTP framing for the sequential client and server: dispatch path,
//! header and buffer bounds, the one-request busy guard, and deadline checks.

use forge_remote::{now_unix_ms, RemoteError};
use http_body_util::BodyExt;
use hyper::body::Incoming;
use std::{
    cell::Cell,
    time::{Duration, Instant},
};

pub(super) const PATH: &str = "/forge/v1/dispatch";
pub(super) const MAX_HTTP_HEADERS: usize = 16;
pub(super) const MAX_HTTP_BUFFER: usize = 8192;
pub(super) const MEDIA: &str = "application/json";

pub(super) struct Busy<'a>(pub(super) &'a Cell<bool>);
impl Drop for Busy<'_> {
    fn drop(&mut self) {
        self.0.set(false);
    }
}
pub(super) fn remaining(expires: u64, limit: Duration) -> Result<Duration, RemoteError> {
    let left = expires
        .checked_sub(now_unix_ms()?)
        .filter(|v| *v > 0)
        .ok_or(RemoteError::Deadline {
            may_have_executed: false,
        })?;
    Ok(Duration::from_millis(left).min(limit))
}
pub(crate) fn check_completed_deadline(deadline: Instant, expires: u64) -> Result<(), RemoteError> {
    if Instant::now() >= deadline || now_unix_ms()? >= expires {
        return Err(RemoteError::Deadline {
            may_have_executed: true,
        });
    }
    Ok(())
}
pub(super) async fn bounded_body(mut body: Incoming, limit: usize) -> Result<Vec<u8>, RemoteError> {
    let mut bytes = Vec::new();
    while let Some(frame) = body.frame().await {
        let frame = frame.map_err(|_| RemoteError::InvalidResponse)?;
        if let Some(data) = frame.data_ref() {
            if data.len() > limit.saturating_sub(bytes.len()) {
                return Err(RemoteError::Limit);
            }
            bytes.extend_from_slice(data);
        } else {
            return Err(RemoteError::InvalidResponse);
        }
    }
    Ok(bytes)
}
