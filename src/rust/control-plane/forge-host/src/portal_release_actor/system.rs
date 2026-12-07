//! The system port (systemctl/psql/git/probes) and the portal
//! health probe (SystemPort + PortalProbe in portal_release_actor.py).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use forge_clients::boot::FacadeProvider;
use forge_clients::process::{
    EnvPolicy, ProcessError, ProcessRequest, ProcessResponse, StdinPolicy, StdioPolicy,
    SystemProcessClient, TeardownPolicy, TimeoutPolicy,
};
use forge_core::io_client::IoClient;
use serde_json::{Map, Value};

use crate::portal_release_actor::config::{ActorConfig, ENTRY_PORT, UNIT};

pub trait SystemPort: Send {
    fn call(
        &self,
        argv: &[String],
        timeout_seconds: f64,
        data: Option<&[u8]>,
    ) -> Result<Vec<u8>, String>;
    fn show(&self, key: &str) -> Result<String, String>;
    fn authorize(
        &self,
        job: &Value,
        authority: &Value,
        start: bool,
        plan_sha256: Option<&str>,
    ) -> Result<bool, String>;
    fn current(&self) -> Result<Map<String, Value>, String>;
    fn main_head(&self, config: &ActorConfig) -> Result<String, String>;
    fn reload(&self) -> Result<(), String>;
    fn restart(&self) -> Result<(), String>;
    fn restart_pending(&self) -> Result<bool, String>;
    fn ensure_entry_bridge(&self) -> Result<(), String>;
    fn candidate_start(
        &self,
        config: &ActorConfig,
        release_id: &str,
        binary: &Path,
        candidate_config: &Path,
    ) -> Result<(), String>;
    fn candidate_stop(&self, release_id: &str) -> Result<(), String>;
}

pub struct SubprocessSystem;

/// Build the universal `forge-process` request for one portal-release-actor system call.
pub fn call_request(
    argv: &[String],
    timeout_seconds: f64,
    data: Option<&[u8]>,
) -> Result<ProcessRequest, String> {
    if !timeout_seconds.is_finite() || timeout_seconds <= 0.0 {
        return Err(format!("Invalid timeout_seconds: {timeout_seconds}"));
    }
    Ok(ProcessRequest {
        argv: argv.to_vec(),
        cwd: Some(PathBuf::from("/")),
        env: EnvPolicy::Cleared {
            retain: Vec::new(),
            set: BTreeMap::from([
                ("PATH".to_string(), "/usr/bin:/bin".to_string()),
                ("LANG".to_string(), "C.UTF-8".to_string()),
            ]),
        },
        stdin: match data {
            Some(bytes) => StdinPolicy::Bytes(bytes.to_vec()),
            None => StdinPolicy::Null,
        },
        stdio: StdioPolicy::Capture {
            max_stdout: None,
            max_stderr: None,
            discard_stderr: false,
        },
        timeout: TimeoutPolicy::Bounded(Duration::from_secs_f64(timeout_seconds)),
        teardown: TeardownPolicy::KillChild,
        credentials: None,
    })
}

/// Run a portal-release-actor system command through any universal process `IoClient`.
pub fn run_command_with<C>(
    client: &C,
    argv: &[String],
    timeout_seconds: f64,
    data: Option<&[u8]>,
) -> Result<Vec<u8>, String>
where
    C: IoClient<Request = ProcessRequest, Response = ProcessResponse, Error = ProcessError>
        + ?Sized,
{
    let req = call_request(argv, timeout_seconds, data)?;
    let response = client.execute(req).map_err(|err| match err {
        ProcessError::TimedOut { .. } => "Command timed out".to_string(),
        other => format!("Command failed: {other}"),
    })?;
    if response.status.success() {
        Ok(response.stdout)
    } else {
        Err(format!(
            "Command {} exited with {}",
            argv.join(" "),
            response.status
        ))
    }
}

/// Run a portal-release-actor system command through the core process facade.
pub fn run_command_with_facade(
    facade: &FacadeProvider,
    argv: &[String],
    timeout_seconds: f64,
    data: Option<&[u8]>,
) -> Result<Vec<u8>, String> {
    let client = facade
        .process()
        .map_err(|err| format!("Command failed: {err}"))?;
    run_command_with(client.raw().as_ref(), argv, timeout_seconds, data)
}

/// `SystemPort` implementation executing bounded commands through a `FacadeProvider`.
#[derive(Clone, Debug)]
pub struct FacadeSubprocessSystem {
    facade: FacadeProvider,
}

impl FacadeSubprocessSystem {
    pub fn new(facade: FacadeProvider) -> Self {
        Self { facade }
    }
}

fn run_command(
    argv: &[String],
    timeout_seconds: f64,
    data: Option<&[u8]>,
) -> Result<Vec<u8>, String> {
    run_command_with(&SystemProcessClient::default(), argv, timeout_seconds, data)
}

fn strings(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| value.to_string()).collect()
}

impl SystemPort for SubprocessSystem {
    fn call(
        &self,
        argv: &[String],
        timeout_seconds: f64,
        data: Option<&[u8]>,
    ) -> Result<Vec<u8>, String> {
        run_command(argv, timeout_seconds, data)
    }

    fn show(&self, key: &str) -> Result<String, String> {
        operations::port_show(self, key)
    }

    fn authorize(
        &self,
        job: &Value,
        authority: &Value,
        start: bool,
        plan_sha256: Option<&str>,
    ) -> Result<bool, String> {
        operations::port_authorize(self, job, authority, start, plan_sha256)
    }

    fn current(&self) -> Result<Map<String, Value>, String> {
        operations::port_current(self)
    }

    fn main_head(&self, config: &ActorConfig) -> Result<String, String> {
        operations::port_main_head(self, config)
    }

    fn reload(&self) -> Result<(), String> {
        operations::port_reload(self)
    }

    fn restart(&self) -> Result<(), String> {
        operations::port_restart(self)
    }

    fn restart_pending(&self) -> Result<bool, String> {
        operations::port_restart_pending(self)
    }

    fn ensure_entry_bridge(&self) -> Result<(), String> {
        operations::port_ensure_entry_bridge(self)
    }

    fn candidate_start(
        &self,
        config: &ActorConfig,
        release_id: &str,
        binary: &Path,
        candidate_config: &Path,
    ) -> Result<(), String> {
        operations::port_candidate_start(self, config, release_id, binary, candidate_config)
    }

    fn candidate_stop(&self, release_id: &str) -> Result<(), String> {
        operations::port_candidate_stop(self, release_id)
    }
}

impl SystemPort for FacadeSubprocessSystem {
    fn call(
        &self,
        argv: &[String],
        timeout_seconds: f64,
        data: Option<&[u8]>,
    ) -> Result<Vec<u8>, String> {
        run_command_with_facade(&self.facade, argv, timeout_seconds, data)
    }

    fn show(&self, key: &str) -> Result<String, String> {
        operations::port_show(self, key)
    }

    fn authorize(
        &self,
        job: &Value,
        authority: &Value,
        start: bool,
        plan_sha256: Option<&str>,
    ) -> Result<bool, String> {
        operations::port_authorize(self, job, authority, start, plan_sha256)
    }

    fn current(&self) -> Result<Map<String, Value>, String> {
        operations::port_current(self)
    }

    fn main_head(&self, config: &ActorConfig) -> Result<String, String> {
        operations::port_main_head(self, config)
    }

    fn reload(&self) -> Result<(), String> {
        operations::port_reload(self)
    }

    fn restart(&self) -> Result<(), String> {
        operations::port_restart(self)
    }

    fn restart_pending(&self) -> Result<bool, String> {
        operations::port_restart_pending(self)
    }

    fn ensure_entry_bridge(&self) -> Result<(), String> {
        operations::port_ensure_entry_bridge(self)
    }

    fn candidate_start(
        &self,
        config: &ActorConfig,
        release_id: &str,
        binary: &Path,
        candidate_config: &Path,
    ) -> Result<(), String> {
        operations::port_candidate_start(self, config, release_id, binary, candidate_config)
    }

    fn candidate_stop(&self, release_id: &str) -> Result<(), String> {
        operations::port_candidate_stop(self, release_id)
    }
}

mod operations;
mod probe;

pub use operations::shell_split;
pub use probe::{portal_probe_factory, PortalProbe, Probe, ProbeFactory};

// ENTRY_PORT is part of the actor's fixed boundary (used by the
// actor's live-health path).
#[allow(dead_code)]
const _ENTRY_PORT_ANCHOR: u32 = ENTRY_PORT;

#[cfg(test)]
mod tests;
