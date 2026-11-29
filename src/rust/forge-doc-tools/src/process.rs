//! Canonical bounded subprocess `IoClient` adapter for `forge-doc-tools`.

use crate::ports::{DocError, DocProcRequest, DocProcResponse};
use forge_core::io_client::IoClient;
use std::process::Command;

/// Production bounded subprocess adapter implementing `IoClient`.
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemDocProcess;

impl IoClient for SystemDocProcess {
    type Request = DocProcRequest;
    type Response = DocProcResponse;
    type Error = DocError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        if request.program.trim().is_empty() {
            return Err(DocError::Process("empty program name".into()));
        }
        let mut cmd = Command::new(&request.program);
        cmd.args(&request.args);
        for (k, v) in &request.env_overrides {
            cmd.env(k, v);
        }
        let output = cmd
            .output()
            .map_err(|e| DocError::Process(format!("spawn {}: {e}", request.program)))?;
        Ok(DocProcResponse {
            exit_code: output.status.code().unwrap_or(-1),
            stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        })
    }
}
