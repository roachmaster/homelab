//! Public entry points for standalone distributed inference runs.

use crate::PgConfig;
use forge_work::WorkError;
use serde_json::Value;

pub use crate::manager::strategies::inference_runs::{
    DEFAULT_MODEL, RECONCILE_BATCH, SECOND_MODEL,
};

pub fn submit(
    pg: &PgConfig,
    body: &Value,
    key: Option<&str>,
    default_model: &str,
    allow_partial: bool,
) -> Result<Value, WorkError> {
    crate::boot::inference_runs(pg).submit(body, key, default_model, allow_partial)
}

pub fn lookup(pg: &PgConfig, id: &str, after: Option<i64>) -> Result<Value, WorkError> {
    crate::boot::inference_runs(pg).lookup(id, after)
}

/// Drain standalone results handled by the inference manager.
pub fn reconcile(pg: &PgConfig) -> Result<usize, WorkError> {
    crate::boot::inference_runs(pg).reconcile()
}
