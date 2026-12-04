//! Read-only probes of deployed agent proxy smoke workspaces.

use crate::error::K8sError;
use crate::port::{K3sRequest, K3sResponse};
use forge_core::io_client::IoClient;
use serde::{Deserialize, Serialize};

pub const NAMESPACE: &str = "cicd";
const WORKTREE: &str = "/workspace/homelab";
const CODEX_REF: &str = "refs/remotes/codex/feature/codex";

/// Deployment identity admitted by the smoke command.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Agent {
    #[serde(rename = "codex")]
    Codex,
    #[serde(rename = "grok")]
    Grok,
    #[serde(rename = "agy")]
    Antigravity,
    #[serde(rename = "muse")]
    Muse,
}

impl Agent {
    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::Codex => "codex",
            Self::Grok => "grok",
            Self::Antigravity => "agy",
            Self::Muse => "muse",
        }
    }
}

impl std::str::FromStr for Agent {
    type Err = K8sError;

    fn from_str(name: &str) -> Result<Self, Self::Err> {
        match name {
            "codex" => Ok(Self::Codex),
            "grok" => Ok(Self::Grok),
            "agy" => Ok(Self::Antigravity),
            "muse" => Ok(Self::Muse),
            _ => Err(K8sError::Validation(
                "expected codex, grok, agy, or muse".into(),
            )),
        }
    }
}

/// A fixed command within the smoke container.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Probe {
    CliVersion,
    CliHelp,
    Branch,
    Head,
    WorktreeStatus,
    CodexRef,
    CodexReachability,
}

impl Probe {
    pub(crate) fn argv(self, agent: Agent) -> Vec<String> {
        if matches!(self, Self::CliVersion | Self::CliHelp) {
            let flag = if self == Self::CliVersion {
                "--version"
            } else {
                "--help"
            };
            return vec![
                "/usr/bin/env".into(),
                "-C".into(),
                "/workspace/home".into(),
                format!("/workspace/bin/{}", agent.name()),
                flag.into(),
            ];
        }
        let args: &[&str] = match self {
            Self::Branch => &["symbolic-ref", "--short", "HEAD"],
            Self::Head => &["rev-parse", "--verify", "HEAD"],
            Self::WorktreeStatus => &["status", "--porcelain=v1"],
            Self::CodexRef => &["for-each-ref", "--format=%(objectname)", CODEX_REF],
            Self::CodexReachability => &["rev-list", "--count", CODEX_REF, "--not", "HEAD"],
            Self::CliVersion | Self::CliHelp => unreachable!(),
        };
        ["/usr/bin/git", "--no-optional-locks", "-C", WORKTREE]
            .into_iter()
            .chain(args.iter().copied())
            .map(str::to_owned)
            .collect()
    }
}

/// Observed CLI execution and Git state from the running container.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Report {
    pub agent: Agent,
    pub branch: String,
    pub head: String,
    pub worktree_clean: bool,
    pub cli_version: String,
    pub codex_ref: Option<String>,
    pub includes_codex: bool,
}

/// Run the probes through the injected cluster port and verify branch identity.
pub(crate) fn check(
    cluster: &impl IoClient<Request = K3sRequest, Response = K3sResponse, Error = K8sError>,
    agent: Agent,
) -> Result<Report, K8sError> {
    let run = |probe| cluster.execute(K3sRequest::AgentSmokeExec { agent, probe });
    let require = |probe| {
        let output = run(probe)?;
        if output.exit_code != 0 {
            return Err(probe_error(probe, output.exit_code));
        }
        Ok(output.stdout_str().trim().to_owned())
    };
    let branch = require(Probe::Branch)?;
    if branch != format!("feature/{}", agent.name()) {
        return Err(K8sError::Validation(
            "smoke checkout branch differs from the agent assignment".into(),
        ));
    }
    let head = require(Probe::Head)?;
    let worktree_clean = require(Probe::WorktreeStatus)?.is_empty();
    let cli_version = require(Probe::CliVersion)?;
    require(Probe::CliHelp)?;
    let codex_ref = require(Probe::CodexRef)?;
    let codex_ref = (!codex_ref.is_empty()).then_some(codex_ref);
    let includes_codex = if codex_ref.is_some() {
        require(Probe::CodexReachability)?
            .parse::<u64>()
            .map_err(|_| K8sError::Validation("invalid Codex reachability result".into()))?
            == 0
    } else {
        false
    };
    Ok(Report {
        agent,
        branch,
        head,
        worktree_clean,
        cli_version,
        codex_ref,
        includes_codex,
    })
}

fn probe_error(probe: Probe, exit_code: i32) -> K8sError {
    K8sError::CommandFailed {
        command: format!("agent smoke pod {probe:?}"),
        exit_code,
        stderr: "the in-pod check did not succeed".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::K3sConfig;
    use crate::port::CliK3sClient;
    use forge_clients::process::boot::memory::MemoryProcessClient;
    use forge_clients::process::ProcessService;
    use std::sync::Arc;

    #[test]
    fn live_report_distinguishes_an_available_ref_from_an_incorporated_ref() {
        for (missing, includes_codex) in [("0\n", true), ("17\n", false)] {
            let process = MemoryProcessClient::new();
            for stdout in [
                "feature/agy\n",
                "head\n",
                "",
                "1.5.17\n",
                "help text",
                "codex-head\n",
                missing,
            ] {
                process.push_exit(0, stdout.as_bytes(), b"");
            }
            let client = CliK3sClient::new(
                K3sConfig::default(),
                Arc::new(ProcessService::from_io(process)),
            );
            let report = check(&client, Agent::Antigravity).unwrap();
            assert_eq!(report.cli_version, "1.5.17");
            assert_eq!(report.codex_ref.as_deref(), Some("codex-head"));
            assert_eq!(report.includes_codex, includes_codex);
            assert!(report.worktree_clean);
        }
    }

    #[test]
    fn exec_argv_binds_the_muse_deployment_and_cli() {
        let request = crate::k3s::args::build_k3s_process_request(
            &K3sConfig::default(),
            &K3sRequest::AgentSmokeExec {
                agent: Agent::Muse,
                probe: Probe::CliVersion,
            },
        )
        .unwrap();
        assert!(request.argv.ends_with(
            &[
                "exec",
                "deployment/forge-muse-proxy-smoke",
                "--namespace",
                "cicd",
                "--container",
                "smoke",
                "--",
                "/usr/bin/timeout",
                "--kill-after=2s",
                "20s",
                "/usr/bin/env",
                "-C",
                "/workspace/home",
                "/workspace/bin/muse",
                "--version",
            ]
            .map(str::to_owned)
        ));
    }

    #[test]
    fn exec_argv_is_bound_to_the_selected_agent_and_fixed_command() {
        let request = crate::k3s::args::build_k3s_process_request(
            &K3sConfig::default(),
            &K3sRequest::AgentSmokeExec {
                agent: Agent::Grok,
                probe: Probe::CliHelp,
            },
        )
        .unwrap();
        assert!(request.argv.ends_with(
            &[
                "exec",
                "deployment/forge-grok-proxy-smoke",
                "--namespace",
                "cicd",
                "--container",
                "smoke",
                "--",
                "/usr/bin/timeout",
                "--kill-after=2s",
                "20s",
                "/usr/bin/env",
                "-C",
                "/workspace/home",
                "/workspace/bin/grok",
                "--help",
            ]
            .map(str::to_owned)
        ));
    }
}
