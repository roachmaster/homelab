//! PostgreSQL composition for the loopback verifier daemon.

pub mod boot;
mod stage1;

pub use stage1::PgStage1EvidenceAppend;
