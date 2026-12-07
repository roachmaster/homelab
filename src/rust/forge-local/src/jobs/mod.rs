//! Bounded, volatile, manually stepped local jobs; not OS processes or a scheduler.
//!
//! LocalPrincipal is trusted in-process selection, NOT authenticated identity.
//! Active intent keys do not expire; terminal result and intent expire together
//! on later calls. Once gone, lookup is NotVisible and key reuse may create work.
//! No unexpired record is evicted to admit more work. No durable acceptance,
//! restart recovery, automatic retry, remote ingress, background progress or
//! preemption is supplied. Blocking terminal reads pause the explicit owner pump.
//!
//! Program/policy/clock/destructor code is trusted. Panics propagate and poison
//! the handle; this is fail-closed detection, not rollback or safe recovery.
//! Quotas bound retained counter data, not arbitrary replacement-code allocations.
mod contract;
mod engine;
mod factory;
mod program;
pub use contract::*;
pub use engine::JobsHandle;
pub use factory::{register, register_with, JobsFactories, JobsFactory};
pub use program::*;
#[cfg(test)]
mod tests;
