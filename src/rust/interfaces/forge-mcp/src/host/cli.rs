//! CLI command parsing, execution, and rendering for `forge-mcp-host`
//! telemetry views (`dora-metrics`, `toc-telemetry`) over the existing MCP host
//! backend — no new service.

use crate::host::{boot, Backend, FakePort, McpServer};
use crate::{
    response_to_json, DoraMetricsQuery, DoraMetricsView, McRequest, McResponse, TocTelemetryQuery,
    TocTelemetryView,
};
use forge_core::provider::InstanceProvider;

pub const DORA_METRICS_USAGE: &str = "usage: forge-mcp-host dora-metrics --owner <OWNER> --project <PROJECT> [--boundary internal|external] [--dsn <PG_DSN>] [--backend fake|live] [--format json|text]";
pub const TOC_TELEMETRY_USAGE: &str = "usage: forge-mcp-host toc-telemetry --owner <OWNER> --project <PROJECT> [--boundary internal|external] [--open-only] [--dsn <PG_DSN>] [--backend fake|live] [--format json|text]";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutputFormat {
    Json,
    Text,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BackendMode {
    Auto,
    Fake,
    Live,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HostAction {
    Serve {
        http_addr: Option<String>,
    },
    Telemetry {
        request: McRequest,
        dsn: Option<String>,
        backend: BackendMode,
        format: OutputFormat,
    },
}

/// Parse `forge-mcp-host` CLI arguments into either server mode or a read-only
/// 0090 telemetry command. Rejects invalid flags/queries before any I/O.
pub fn parse_args(args: &[String]) -> Result<HostAction, String> {
    match args.first().map(String::as_str) {
        Some("dora-metrics") => parse_telemetry_args(&args[1..], false),
        Some("toc-telemetry") => parse_telemetry_args(&args[1..], true),
        _ => {
            let mut http_addr = None;
            let mut i = 0;
            while i < args.len() {
                match args[i].as_str() {
                    "--http" => {
                        let addr = args
                            .get(i + 1)
                            .ok_or_else(|| "--http requires a bind address".to_owned())?;
                        http_addr = Some(addr.clone());
                        i += 2;
                    }
                    other => return Err(format!("unknown argument {other}")),
                }
            }
            Ok(HostAction::Serve { http_addr })
        }
    }
}

fn parse_telemetry_args(rest: &[String], is_toc: bool) -> Result<HostAction, String> {
    let usage = if is_toc {
        TOC_TELEMETRY_USAGE
    } else {
        DORA_METRICS_USAGE
    };
    let mut owner_id: Option<String> = None;
    let mut project_alias: Option<String> = None;
    let mut boundary = "internal".to_owned();
    let mut open_only = false;
    let mut dsn: Option<String> = None;
    let mut backend = BackendMode::Auto;
    let mut format = OutputFormat::Json;

    let mut i = 0;
    while i < rest.len() {
        match rest[i].as_str() {
            "--owner" => {
                owner_id = Some(
                    rest.get(i + 1)
                        .ok_or_else(|| format!("--owner requires a value\n{usage}"))?
                        .clone(),
                );
                i += 2;
            }
            "--project" => {
                project_alias = Some(
                    rest.get(i + 1)
                        .ok_or_else(|| format!("--project requires a value\n{usage}"))?
                        .clone(),
                );
                i += 2;
            }
            "--boundary" => {
                boundary = rest
                    .get(i + 1)
                    .ok_or_else(|| format!("--boundary requires a value\n{usage}"))?
                    .clone();
                i += 2;
            }
            "--dsn" => {
                dsn = Some(
                    rest.get(i + 1)
                        .ok_or_else(|| format!("--dsn requires a value\n{usage}"))?
                        .clone(),
                );
                i += 2;
            }
            "--backend" => {
                let val = rest
                    .get(i + 1)
                    .ok_or_else(|| format!("--backend requires fake or live\n{usage}"))?;
                backend = match val.as_str() {
                    "fake" => BackendMode::Fake,
                    "live" => BackendMode::Live,
                    other => {
                        return Err(format!(
                            "--backend must be fake or live, got {other:?}\n{usage}"
                        ))
                    }
                };
                i += 2;
            }
            "--format" => {
                let val = rest
                    .get(i + 1)
                    .ok_or_else(|| format!("--format requires json or text\n{usage}"))?;
                format = match val.as_str() {
                    "json" => OutputFormat::Json,
                    "text" => OutputFormat::Text,
                    other => {
                        return Err(format!(
                            "--format must be json or text, got {other:?}\n{usage}"
                        ))
                    }
                };
                i += 2;
            }
            "--open-only" if is_toc => {
                open_only = true;
                i += 1;
            }
            other => return Err(format!("unknown argument {other}\n{usage}")),
        }
    }

    let owner_id = owner_id.ok_or_else(|| format!("--owner is required\n{usage}"))?;
    let project_alias = project_alias.ok_or_else(|| format!("--project is required\n{usage}"))?;

    let request = if is_toc {
        let query = TocTelemetryQuery {
            owner_id,
            project_alias,
            visibility_boundary: boundary,
            include_resolved_gates: !open_only,
        };
        query.validate().map_err(|msg| format!("{msg}\n{usage}"))?;
        McRequest::TocTelemetry(query)
    } else {
        let query = DoraMetricsQuery {
            owner_id,
            project_alias,
            visibility_boundary: boundary,
        };
        query.validate().map_err(|msg| format!("{msg}\n{usage}"))?;
        McRequest::DoraMetrics(query)
    };

    Ok(HostAction::Telemetry {
        request,
        dsn,
        backend,
        format,
    })
}

/// Assemble the selected `McpServer` backend (live PG16 via production registrar or fake),
/// execute the typed telemetry request, and render deterministic output.
pub async fn run_telemetry_command(
    request: McRequest,
    dsn: Option<String>,
    backend: BackendMode,
    format: OutputFormat,
) -> Result<String, String> {
    let env_dsn = std::env::var("FORGE_MCP_PG_DSN").ok();
    let env_live = std::env::var("FORGE_MCP_BACKEND").as_deref() == Ok("live");
    let resolved_dsn = dsn.or(env_dsn);
    let use_live = match backend {
        BackendMode::Live => true,
        BackendMode::Fake => false,
        BackendMode::Auto => env_live || resolved_dsn.is_some(),
    };

    let server = if use_live {
        let Some(pg_dsn) = resolved_dsn else {
            return Err("live telemetry requires --dsn or FORGE_MCP_PG_DSN".into());
        };
        boot::assemble(boot::Config {
            pg_dsn: Some(pg_dsn),
            dispatch_url: std::env::var("FORGE_MCP_DISPATCH_URL")
                .unwrap_or_else(|_| "http://127.0.0.1:18083/v1/dispatch".into()),
            token: None,
            require_mission_control: false,
        })
        .map_err(|e| e.to_string())?
        .acquire()
        .map_err(|e| e.to_string())?
        .clone()
    } else {
        McpServer::new(Backend::Fake(FakePort))
    };

    let response = server.execute(request).await.map_err(|e| e.to_string())?;
    render_response(&response, format)
}

pub fn render_response(response: &McResponse, format: OutputFormat) -> Result<String, String> {
    match format {
        OutputFormat::Json => {
            serde_json::to_string_pretty(&response_to_json(response)).map_err(|e| e.to_string())
        }
        OutputFormat::Text => match response {
            McResponse::DoraMetrics(v) => Ok(render_dora_text(v)),
            McResponse::TocTelemetry(v) => Ok(render_toc_text(v)),
            other => Err(format!("unexpected non-telemetry response: {other:?}")),
        },
    }
}

fn fmt_opt(val: Option<f64>) -> String {
    match val {
        Some(v) => format!("{v:.2}"),
        None => "n/a".into(),
    }
}

fn render_dora_text(v: &DoraMetricsView) -> String {
    format!(
        "DORA-5 ({}/{}): deployments={} freq/day={:.2} span_days={:.2} lead_avg_s={} lead_p50_s={} failed={} cfr_pct={} recovered={} recovery_avg_s={} recovery_p50_s={} rework={} rework_pct={}",
        v.owner_id,
        v.project_alias,
        v.deployment_count,
        v.deployment_frequency_per_day,
        v.active_span_days,
        fmt_opt(v.lead_time_seconds_avg),
        fmt_opt(v.lead_time_seconds_p50),
        v.failed_deployment_count,
        fmt_opt(v.change_fail_percentage),
        v.recovered_failure_count,
        fmt_opt(v.failed_deployment_recovery_seconds_avg),
        fmt_opt(v.failed_deployment_recovery_seconds_p50),
        v.rework_deployment_count,
        fmt_opt(v.deployment_rework_rate_percentage),
    )
}

fn render_toc_text(v: &TocTelemetryView) -> String {
    let mut lines = Vec::new();
    lines.push(format!(
        "TOC ({}/{}): wip_states={} gate_decisions={} (open={}, resolved={}) gate_total_dwell_s={:.2} gate_p95_dwell_s={} escape_clusters={}",
        v.owner_id,
        v.project_alias,
        v.wip_aging.len(),
        v.authorization_gate_summary.total_gate_decisions,
        v.authorization_gate_summary.open_gate_decisions,
        v.authorization_gate_summary.resolved_gate_decisions,
        v.authorization_gate_summary.total_wait_dwell_seconds,
        fmt_opt(v.authorization_gate_summary.p95_wait_dwell_seconds),
        v.defect_escapes.len(),
    ));
    for row in &v.wip_aging {
        lines.push(format!(
            "  wip state={} count={} avg_s={:.2} max_s={:.2} p95_s={:.2}",
            row.work_state,
            row.wip_count,
            row.avg_dwell_seconds,
            row.max_dwell_seconds,
            row.p95_dwell_seconds,
        ));
    }
    for gate in &v.authorization_gate_dwell {
        lines.push(format!(
            "  gate decision={} transition={} rule={} open={} dwell_s={:.2}",
            gate.decision_id, gate.transition, gate.rule_id, gate.is_open, gate.wait_dwell_seconds,
        ));
    }
    for esc in &v.defect_escapes {
        lines.push(format!(
            "  escape expected={} caught={} code={} ({}) count={} escaped={}",
            esc.expected_catch_stage,
            esc.caught_at_stage,
            esc.defect_code,
            esc.defect_category,
            esc.defect_count,
            esc.escaped_count,
        ));
    }
    lines.join("\n")
}
