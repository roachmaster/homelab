//! Single-slot FIFO subprocess supervisor and run-log retention.

mod engine;
mod log_retention;

pub use engine::{now_ms, EngineStats, SupervisorEngine};
