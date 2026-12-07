//! Provider clock and civil-date helpers.

use std::sync::Arc;

/// A clock returning the current UTC instant as an RFC3339 `Z` string.
pub type UsageClock = Arc<dyn Fn() -> String + Send + Sync>;

pub fn system_clock() -> UsageClock {
    Arc::new(utc_now_iso)
}

/// Civil-date conversion (Howard Hinnant's algorithm), matching the
/// other Forge crates' local helpers.
pub(crate) fn iso_from_epoch(seconds: i64) -> String {
    let days = seconds.div_euclid(86_400);
    let secs = seconds.rem_euclid(86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if month <= 2 { year + 1 } else { year };
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        secs / 3600,
        (secs % 3600) / 60,
        secs % 60
    )
}

pub fn utc_now_iso() -> String {
    let seconds = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|value| value.as_secs() as i64)
        .unwrap_or(0);
    iso_from_epoch(seconds)
}
