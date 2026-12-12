//! Scoped front-door admission adapter for `POST /forge/v1/dispatch` with
//! `Forge-Destination: guardian.rc_smoke.run` (`Forge-Contract-Version: 1`,
//! authorized principal `forge_branch_guardian`) plus bounded `ProcessOps`
//! launcher for `charts/forge-rc-smoke` (full 40-hex `sourceCommit`).

use super::credentials::{constant_time_eq, load_scoped_token};
use super::{dispatch_destination, parse_body, request_id, Request, Services, CANONICAL_DISPATCH};
use forge_clients::process::{EnvPolicy, ProcessOps, StdioPolicy, TimeoutPolicy};
use forge_core::ingress::{Envelope, Header};
use forge_core::io_client::IoClient;
use forge_work::branch_guardian::routes::GUARDIAN_PRINCIPAL;
use forge_work::branch_guardian::suite_runner::{
    rc_smoke_bridge, RcSmokeContext, RcSmokeDestination, RcSmokeJobOrder, RcSmokePort,
    SuiteOutcome, MAX_RC_SMOKE_DISPATCH_BYTES, RC_SMOKE_RUN_DESTINATION, RC_SMOKE_RUN_KIND,
};
use forge_work::branch_guardian::GuardianError;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

pub type SharedRcSmokeRunner = Arc<
    dyn IoClient<Request = RcSmokeJobOrder, Response = SuiteOutcome, Error = GuardianError>
        + Send
        + Sync,
>;

pub struct RcSmokeIngress {
    runner: SharedRcSmokeRunner,
    token: String,
}

impl RcSmokeIngress {
    pub fn new(runner: SharedRcSmokeRunner, token: String) -> Self {
        let _ = rc_smoke_bridge().expect("static guardian.rc_smoke.run@1 route registration");
        Self { runner, token }
    }

    pub(super) fn matches_bearer(&self, authorization: &[&str]) -> bool {
        authorization.len() == 1
            && constant_time_eq(authorization[0], &format!("Bearer {}", self.token))
    }
}

/// Load the independent scoped `branch-guardian.token` bearer credential,
/// rejecting collisions with every other reserved runner token.
pub fn load_branch_guardian_token(
    env: &HashMap<String, String>,
    reserved: &[Option<&str>],
) -> Result<Option<String>, String> {
    let reserved: Vec<&str> = reserved.iter().flatten().copied().collect();
    load_scoped_token(env, "branch-guardian.token", &reserved)
}

fn rc_smoke_error(
    status: u16,
    code: &str,
    message: &str,
    correlation: Option<&str>,
) -> (u16, Value, Option<&'static str>) {
    (
        status,
        json!({
            "ok": false,
            "request_id": correlation,
            "error": code,
            "message": message,
        }),
        None,
    )
}

/// Dispatch `POST /forge/v1/dispatch` (`Forge-Destination: guardian.rc_smoke.run`)
/// strictly through the frozen `rc_smoke_bridge()`.
pub(super) fn dispatch_rc_smoke(
    services: &Services,
    request: &Request,
    authorization: &[&str],
) -> (u16, Value, Option<&'static str>) {
    let correlation = request_id(&request.headers);
    if request.path != CANONICAL_DISPATCH {
        return rc_smoke_error(
            404,
            "not_found",
            "guardian.rc_smoke.run requires /forge/v1/dispatch",
            correlation.as_deref(),
        );
    }
    if request.method != "POST" {
        return (
            405,
            json!({
                "ok": false,
                "request_id": correlation,
                "error": "method_not_allowed",
            }),
            Some("POST"),
        );
    }
    let Some(ingress) = &services.rc_smoke else {
        return rc_smoke_error(
            403,
            "denied",
            "guardian.rc_smoke.run is not configured",
            correlation.as_deref(),
        );
    };
    if !ingress.matches_bearer(authorization) {
        return rc_smoke_error(
            403,
            "denied",
            "unrecognized branch-guardian credential",
            correlation.as_deref(),
        );
    }
    let Some(corr) = correlation else {
        return rc_smoke_error(400, "invalid_request_id", "missing Forge-Request-Id", None);
    };
    let Ok(dest) = dispatch_destination(&request.headers) else {
        return rc_smoke_error(
            400,
            "invalid_headers",
            "invalid Forge dispatch headers",
            Some(&corr),
        );
    };
    if dest != RC_SMOKE_RUN_DESTINATION {
        return rc_smoke_error(
            400,
            "invalid_destination",
            "expected guardian.rc_smoke.run",
            Some(&corr),
        );
    }
    if !request.body_headers_ok {
        return rc_smoke_error(
            400,
            "invalid_body_headers",
            "invalid Content-Type or Content-Length",
            Some(&corr),
        );
    }
    let Ok(body) = parse_body(&request.body, MAX_RC_SMOKE_DISPATCH_BYTES) else {
        return rc_smoke_error(
            400,
            "invalid_json",
            "invalid or oversized JSON body",
            Some(&corr),
        );
    };
    if body.get("kind").and_then(Value::as_str) != Some(RC_SMOKE_RUN_KIND) {
        return rc_smoke_error(
            400,
            "invalid_kind",
            "body kind disagrees with guardian.rc_smoke.run",
            Some(&corr),
        );
    }
    let Some(order_value) = body.get("order").cloned() else {
        return rc_smoke_error(400, "missing_order", "missing order payload", Some(&corr));
    };
    let Ok(order) = serde_json::from_value::<RcSmokeJobOrder>(order_value) else {
        return rc_smoke_error(
            400,
            "invalid_order",
            "malformed RcSmokeJobOrder payload",
            Some(&corr),
        );
    };
    if order.validate().is_err() {
        return rc_smoke_error(
            400,
            "invalid_order",
            "RcSmokeJobOrder failed contract validation",
            Some(&corr),
        );
    }
    let Ok(bridge) = rc_smoke_bridge() else {
        return rc_smoke_error(
            503,
            "bridge_unavailable",
            "failed to build rc_smoke bridge",
            Some(&corr),
        );
    };
    let Ok(header) = Header::new(RcSmokeDestination::Run.route(), corr.clone()) else {
        return rc_smoke_error(400, "invalid_header", "invalid route header", Some(&corr));
    };
    let runner_ref: &RcSmokePort<'_> = ingress.runner.as_ref();
    let ctx = RcSmokeContext {
        principal: GUARDIAN_PRINCIPAL,
        runner: runner_ref,
    };
    match bridge.dispatch(Envelope::new(header, order), &ctx) {
        Ok(reply) => (
            200,
            json!({
                "ok": true,
                "request_id": corr,
                "outcome": reply.payload,
            }),
            None,
        ),
        Err(_) => rc_smoke_error(
            503,
            "rc_smoke_unavailable",
            "rc-smoke job launcher failed",
            Some(&corr),
        ),
    }
}

/// Bounded `ProcessOps` launcher for `charts/forge-rc-smoke` Jobs taking the full
/// 40-hex `sourceCommit` and returning structured `SuiteOutcome` receipts.
pub struct CliRcSmokeJobLauncher {
    proc: Arc<dyn ProcessOps>,
    helm_bin: PathBuf,
    kubectl_bin: PathBuf,
    chart_dir: PathBuf,
    kubeconfig: Option<PathBuf>,
    timeout_secs: u64,
}

impl CliRcSmokeJobLauncher {
    pub fn new(
        proc: Arc<dyn ProcessOps>,
        chart_dir: impl Into<PathBuf>,
        kubeconfig: Option<PathBuf>,
    ) -> Self {
        Self {
            proc,
            helm_bin: PathBuf::from("/usr/local/bin/helm"),
            kubectl_bin: PathBuf::from("/usr/local/bin/kubectl"),
            chart_dir: chart_dir.into(),
            kubeconfig,
            timeout_secs: 900,
        }
    }

    fn env_policy(&self) -> EnvPolicy {
        let mut set = BTreeMap::new();
        if let Some(kc) = &self.kubeconfig {
            set.insert("KUBECONFIG".into(), kc.display().to_string());
        }
        EnvPolicy::Cleared {
            retain: vec!["PATH".into(), "HOME".into()],
            set,
        }
    }
}

impl IoClient for CliRcSmokeJobLauncher {
    type Request = RcSmokeJobOrder;
    type Response = SuiteOutcome;
    type Error = GuardianError;

    fn execute(&self, order: RcSmokeJobOrder) -> Result<SuiteOutcome, GuardianError> {
        order.validate()?;

        let mut helm = self.proc.call(self.helm_bin.display().to_string());
        helm = helm
            .arg("upgrade")
            .arg("--install")
            .arg(&order.release_name)
            .arg(self.chart_dir.display().to_string())
            .arg("--namespace")
            .arg(&order.namespace)
            .arg("--set-string")
            .arg(format!("sourceCommit={}", order.source_commit))
            .arg("--set-string")
            .arg(format!("sourcePath={}", order.source_path))
            .arg("--set-string")
            .arg(format!("ownerId={}", order.owner_id));
        if let Some(bin) = &order.smoke_binary_path {
            helm = helm
                .arg("--set-string")
                .arg(format!("smokeBinaryPath={bin}"));
        }
        let install = helm
            .env(self.env_policy())
            .stdio(StdioPolicy::Capture {
                max_stdout: Some(256 * 1024),
                max_stderr: Some(256 * 1024),
                discard_stderr: false,
            })
            .timeout(TimeoutPolicy::Bounded(Duration::from_secs(60)))
            .execute()
            .map_err(|_| GuardianError::Port)?;
        if !install.status.success() {
            return Err(GuardianError::Port);
        }

        let job_ref = format!("job/{}", order.release_name);
        let wait_timeout = format!("--timeout={}s", self.timeout_secs);
        let wait = self
            .proc
            .call(self.kubectl_bin.display().to_string())
            .arg("--namespace")
            .arg(&order.namespace)
            .arg("wait")
            .arg("--for=condition=complete")
            .arg(&wait_timeout)
            .arg(&job_ref)
            .env(self.env_policy())
            .stdio(StdioPolicy::Capture {
                max_stdout: Some(256 * 1024),
                max_stderr: Some(256 * 1024),
                discard_stderr: false,
            })
            .timeout(TimeoutPolicy::Bounded(Duration::from_secs(
                self.timeout_secs.saturating_add(15),
            )))
            .execute()
            .map_err(|_| GuardianError::Port)?;

        if wait.status.success() {
            return Ok(SuiteOutcome::Pass);
        }

        let mut evidence = Vec::new();
        evidence.extend_from_slice(&wait.stderr);
        if let Ok(logs) = self
            .proc
            .call(self.kubectl_bin.display().to_string())
            .arg("--namespace")
            .arg(&order.namespace)
            .arg("logs")
            .arg(&job_ref)
            .arg("--tail=200")
            .env(self.env_policy())
            .stdio(StdioPolicy::Capture {
                max_stdout: Some(512 * 1024),
                max_stderr: Some(64 * 1024),
                discard_stderr: false,
            })
            .timeout(TimeoutPolicy::Bounded(Duration::from_secs(30)))
            .execute()
        {
            evidence.extend_from_slice(&logs.stdout);
        }
        if evidence.is_empty() {
            evidence.extend_from_slice(b"forge-rc-smoke job failed without log output");
        }
        let artifact_sha256 = format!("{:x}", Sha256::digest(&evidence));
        let raw_summary = String::from_utf8_lossy(&evidence);
        let summary_trimmed = raw_summary.trim();
        let summary = if summary_trimmed.is_empty() {
            format!(
                "forge-rc-smoke failed for {} ({})",
                order.source_commit, order.tier_label
            )
        } else {
            summary_trimmed.chars().take(1024).collect()
        };
        Ok(SuiteOutcome::Fail {
            repro_target: "rc-smoke".into(),
            summary,
            artifact_sha256,
        })
    }
}
