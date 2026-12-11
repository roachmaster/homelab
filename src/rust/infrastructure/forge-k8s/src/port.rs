//! Narrow `IoClient` ports and bounded CLI-backed / TCP-backed implementations.

use forge_clients::process::ProcessResponse;
use std::time::Duration;

mod helm;
mod http;
mod k3s;

pub use helm::{CliHelmClient, HelmInstallMode, HelmRequest, HelmResponse};
pub use http::{HttpProbeRequest, HttpProbeResponse, MemoryHttpProbeClient, TcpHttpProbeClient};
pub use k3s::{
    CliK3sClient, HostService, K3sRequest, K3sResponse, KubectlOutput, PostgresSchemaBudget,
    WorkloadLogTarget,
};

/// Sleep abstraction so readiness polling uses real sleeps in production and no-op in tests.
pub trait Sleeper: Send + Sync {
    fn sleep(&self, duration: Duration);
}

/// Production sleeper delegating to `std::thread::sleep`.
#[derive(Clone, Copy, Debug, Default)]
pub struct StdSleeper;

impl Sleeper for StdSleeper {
    fn sleep(&self, duration: Duration) {
        std::thread::sleep(duration);
    }
}

/// Zero-wait sleeper for deterministic offline component tests.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoopSleeper;

impl Sleeper for NoopSleeper {
    fn sleep(&self, _duration: Duration) {}
}

fn process_exit_code(resp: &ProcessResponse) -> i32 {
    match resp.status {
        forge_clients::process::ExitStatus::Exited(code) => code,
        forge_clients::process::ExitStatus::Signaled(sig) => 128 + sig,
    }
}
