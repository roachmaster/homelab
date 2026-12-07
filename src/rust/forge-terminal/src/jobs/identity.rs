//! Startup incarnation base for this process's volatile job identity.
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static SEQUENCE: AtomicU64 = AtomicU64::new(0);

pub(super) fn base_parts(pid: u32, nanos: u128, sequence: u64) -> Result<String, String> {
    let nanos = u64::try_from(nanos).map_err(|_| "startup timestamp exceeds u64 nanoseconds")?;
    Ok(format!("{pid:x}.{nanos:x}.{sequence:x}"))
}
pub(crate) fn fresh_base() -> Result<String, String> {
    let sequence = SEQUENCE
        .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
        .map_err(|_| "startup sequence exhausted")?;
    let time = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| "startup clock predates Unix epoch")?;
    base_parts(std::process::id(), time.as_nanos(), sequence)
}
