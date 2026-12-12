//! k3s cluster/bootstrap tasks, pure argv builders, and output parsers.

pub mod agent_job;
pub mod args;
mod operator_process;
pub mod parse;
mod postgres_schema;
pub mod postgres_sql;
pub mod release_snapshot;
mod runtime_smoke;
pub mod schema_pipeline;
pub mod tasks;
