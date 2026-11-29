//! Canonical bounded subprocess `IoClient` adapter for `forge-asset-cook`.

use crate::error::CookError;
use crate::ports::{RasterProcRequest, RasterProcResponse};
use forge_core::io_client::IoClient;
use std::process::Command;

/// Production bounded subprocess adapter implementing `IoClient`.
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemRasterProcess;

impl IoClient for SystemRasterProcess {
    type Request = RasterProcRequest;
    type Response = RasterProcResponse;
    type Error = CookError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        if request.program.trim().is_empty() {
            return Err(CookError::Process("empty program name".into()));
        }
        let mut cmd = Command::new(&request.program);
        cmd.args(&request.args);
        for (k, v) in &request.env_overrides {
            cmd.env(k, v);
        }
        let output = cmd
            .output()
            .map_err(|e| CookError::Process(format!("spawn {}: {e}", request.program)))?;
        Ok(RasterProcResponse {
            exit_code: output.status.code().unwrap_or(-1),
            stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        })
    }
}
