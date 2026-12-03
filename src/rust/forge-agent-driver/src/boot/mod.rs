//! Standard `boot` module for `forge-agent-driver`.
//!
//! Exports `GROUP_ID` and `*_BINDING` constants, pure `Config`, typed
//! `BootError`, `IoClient` ports wrapping `benchmark` (fixture/HTTP) and
//! `command_policy` (fixed command grammar execution), repeatable `Factory`
//! impls, effect-free `register` / `register_with`, and `boot::memory` doubles.

mod registration;

#[cfg(any(test, feature = "test-doubles"))]
pub use registration::memory;

pub use registration::{
    register, register_with, register_with_facade, BenchmarkFactory, BenchmarkRequest,
    BenchmarkResponse, BootError, CommandPolicyFactory, CommandPolicyRequest,
    CommandPolicyResponse, Config, FacadeCommandPolicyClient, FacadeFactories, Factories,
    GenericFactories, InjectedFactory, SystemBenchmarkClient, SystemCommandPolicyClient,
    BENCHMARK_BINDING, COMMAND_POLICY_BINDING, GROUP_ID,
};
