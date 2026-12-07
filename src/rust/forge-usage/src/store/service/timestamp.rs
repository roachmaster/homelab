//! UTC timestamp formatting for usage store rows.

use crate::provider::iso_from_epoch;

/// Format an epoch-seconds instant the way Python's
/// datetime.isoformat() + Z replacement does (6-digit micros when
/// nonzero).
pub fn format_timestamp(epoch_seconds: f64) -> String {
    let whole = epoch_seconds.floor() as i64;
    let micros = ((epoch_seconds - whole as f64) * 1_000_000.0).round() as i64;
    let (whole, micros) = if micros >= 1_000_000 {
        (whole + 1, micros - 1_000_000)
    } else {
        (whole, micros)
    };
    let base = iso_from_epoch(whole);
    if micros == 0 {
        base
    } else {
        format!("{}.{micros:06}Z", &base[..base.len() - 1])
    }
}
