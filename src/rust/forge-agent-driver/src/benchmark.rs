//! Compare independent Forge chat responses on fixed command
//! fixtures (benchmark.py, library part; the CLI lives in the
//! forge-agent-driver bin).

mod cases;
mod error;
mod forge;
mod run;
mod runtime;
mod score;
mod stamp;

pub use cases::{check_fixtures, load_cases, Case};
pub use error::ForgeError;
pub use forge::Forge;
pub use run::{run_benchmark, run_benchmark_with, run_benchmark_with_provider};
pub use runtime::{LocalForgeClient, LocalForgeClientFactory, RuntimeRequest};
pub use score::score;
pub use stamp::utc_stamp;

pub const DRIVER: &str = "forge-agent-driver";
pub const MODELS: [&str; 2] = ["gpt-oss-20b", "qwen2.5-coder-7b"];
pub const TOKEN_PATH: &str = "/etc/homelab-forge/web/llama.token";
pub const RESULTS_PATH: &str = "/mnt/data/forge-homelab/agent-driver/runs";
pub const LOCK_PATH: &str = "/run/forge-agent-benchmark.lock";
pub const SYSTEM: &str = "Output exactly one plain-text shell command on one line, with no explanation or Markdown. Use only wc -l, sort (optionally -u), head -n, grep (optionally -n or -F), or cut -d, -f2. You may pipe to uniq. Use only the supplied fixture filename and no path prefix.";

#[cfg(test)]
#[path = "benchmark_test.rs"]
mod tests;
