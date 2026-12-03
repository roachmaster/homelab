//! Compatibility exports for existing CI event store callers.

pub use crate::ci_event_store::{
    PgCiEventListener as PgJenkinsListener, PgCiEventStore as PgJenkinsStore,
};
