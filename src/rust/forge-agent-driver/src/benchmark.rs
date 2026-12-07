//! Compare independent Forge chat responses on fixed command
//! fixtures (benchmark.py, library part; the CLI lives in the
//! forge-agent-driver bin).

mod cases;
mod constants;
mod error;
mod forge;
mod run;
mod runtime;
mod score;
mod stamp;

pub use cases::{check_fixtures, load_cases, Case};
pub use constants::{DRIVER, LOCK_PATH, MODELS, RESULTS_PATH, SYSTEM, TOKEN_PATH};
pub use error::ForgeError;
pub use forge::Forge;
pub use run::{run_benchmark, run_benchmark_with, run_benchmark_with_provider};
pub use runtime::{LocalForgeClient, LocalForgeClientFactory, RuntimeRequest};
pub use score::score;
pub use stamp::utc_stamp;

#[cfg(test)]
#[path = "benchmark_test.rs"]
mod tests;
