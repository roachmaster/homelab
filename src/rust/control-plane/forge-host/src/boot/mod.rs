//! L4 composition root `boot` module for `forge-host`.
//!
//! Stages every upstream capability crate's `boot::register(...)` into a single
//! `forge_core::bootstrap::Registry`, validates ordering and completeness at
//! `Registry::freeze()`, unpacks `into_factories()` in declared order, binds
//! 2-stage recipes, wraps handles in `Singleton` / `Transient` providers, and
//! drops all partial instances if any `create()` fails so no partial host is
//! ever published.

#[path = "../host/boot/registration.rs"]
mod registration;

#[cfg(any(test, feature = "test-doubles"))]
pub use registration::memory;

pub use registration::{
    assemble_coding_worker, assemble_external_delivery, assemble_gpu_worker,
    assemble_publication_worker, assemble_runner, register, register_daemon, BootError,
    CodingWorkerHost, Config, DaemonKind, DaemonPlan, DaemonPlanFactory, ExternalDeliveryHost,
    Factories, GpuWorkerHost, PublicationWorkerHost, RunnerHost, CODING_WORKER_BINDING,
    EXTERNAL_DELIVERY_BINDING, GPU_WORKER_BINDING, GROUP_ID, PUBLICATION_WORKER_BINDING,
    RUNNER_BINDING,
};
