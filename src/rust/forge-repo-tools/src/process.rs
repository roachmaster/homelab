//! Canonical bounded subprocess `IoClient` adapter for `forge-repo-tools`.

use crate::error::RepoToolError;
use crate::ports::{RepoProcRequest, RepoProcResponse};
use forge_core::io_client::IoClient;
use std::process::Command;

/// Production bounded subprocess adapter implementing `IoClient`.
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemRepoProcess;

impl IoClient for SystemRepoProcess {
    type Request = RepoProcRequest;
    type Response = RepoProcResponse;
    type Error = RepoToolError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        if request.program.trim().is_empty() {
            return Err(RepoToolError::Process("empty program name".into()));
        }
        let mut cmd = Command::new(&request.program);
        cmd.args(&request.args);
        if let Some(cwd) = &request.cwd {
            cmd.current_dir(cwd);
        }
        for (k, v) in &request.env_overrides {
            cmd.env(k, v);
        }
        if request.inherit_stdio {
            let status = cmd
                .status()
                .map_err(|e| RepoToolError::Process(format!("spawn {}: {e}", request.program)))?;
            Ok(RepoProcResponse {
                exit_code: status.code().unwrap_or(-1),
                stdout: Vec::new(),
                stderr: Vec::new(),
            })
        } else {
            let output = cmd
                .output()
                .map_err(|e| RepoToolError::Process(format!("spawn {}: {e}", request.program)))?;
            Ok(RepoProcResponse {
                exit_code: output.status.code().unwrap_or(-1),
                stdout: output.stdout,
                stderr: output.stderr,
            })
        }
    }
}
