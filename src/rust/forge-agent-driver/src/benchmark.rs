//! Compare independent Forge chat responses on fixed command
//! fixtures (benchmark.py, library part; the CLI lives in the
//! forge-agent-driver bin).

mod cases;
mod error;
mod forge;
mod run;
mod runtime;
mod score;

pub use cases::{check_fixtures, load_cases, Case};
pub use error::ForgeError;
pub use forge::Forge;
pub use run::{run_benchmark, run_benchmark_with, run_benchmark_with_provider};
pub use runtime::{LocalForgeClient, LocalForgeClientFactory, RuntimeRequest};
pub use score::score;

pub const DRIVER: &str = "forge-agent-driver";
pub const MODELS: [&str; 2] = ["gpt-oss-20b", "qwen2.5-coder-7b"];
pub const TOKEN_PATH: &str = "/etc/homelab-forge/web/llama.token";
pub const RESULTS_PATH: &str = "/mnt/data/forge-homelab/agent-driver/runs";
pub const LOCK_PATH: &str = "/run/forge-agent-benchmark.lock";
pub const SYSTEM: &str = "Output exactly one plain-text shell command on one line, with no explanation or Markdown. Use only wc -l, sort (optionally -u), head -n, grep (optionally -n or -F), or cut -d, -f2. You may pipe to uniq. Use only the supplied fixture filename and no path prefix.";

/// UTC stamp "%Y%m%dT%H%M%SZ" from the system clock.
pub fn utc_stamp() -> String {
    let seconds = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0);
    let days = seconds.div_euclid(86_400);
    let day_seconds = seconds.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}{month:02}{day:02}T{:02}{:02}{:02}Z",
        day_seconds / 3600,
        (day_seconds % 3600) / 60,
        day_seconds % 60
    )
}

fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if month <= 2 { year + 1 } else { year }, month, day)
}

#[cfg(test)]
#[path = "benchmark_test.rs"]
mod tests;
