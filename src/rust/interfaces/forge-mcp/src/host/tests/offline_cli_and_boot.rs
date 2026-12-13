use forge_core::provider::{Factory, InstanceProvider};
use forge_mcp::host::boot::{
    assemble, assemble_with_reads, register, Config as HostBootConfig, ServerRecipe, GROUP_ID,
};
use forge_mcp::host::{
    Backend, FakePort, LivePort, McpServer, ReadClient, ReadFuture, ReadRequest, ServerHandler,
};
use forge_mcp::{
    Decide, DoraMetricsView, McError, McRequest, McResponse, MissionControlPort,
    TocAuthorizationGateSummaryView, TocTelemetryView, WorkSubmit,
};
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::thread;

fn bin_cmd(bin: &str) -> Command {
    let mut cmd = Command::new(bin);
    cmd.stdin(Stdio::null());
    if let Ok(profile) = std::env::var("LLVM_PROFILE_FILE") {
        cmd.env("LLVM_PROFILE_FILE", profile);
    }
    cmd
}

fn spawn_dispatch_server(status_line: &'static str, body: String) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            let mut buf = [0u8; 4096];
            let _ = stream.read(&mut buf);
            let resp = format!(
                "HTTP/1.1 {status_line}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(resp.as_bytes());
        }
    });
    format!("http://{addr}/v1/dispatch")
}

#[derive(Clone)]
struct StubReads;

impl ReadClient for StubReads {
    fn execute(&self, request: ReadRequest) -> ReadFuture<'_> {
        Box::pin(async move {
            match request {
                ReadRequest::Work { .. } => Err(McError::NotFound {
                    what: "task".into(),
                }),
                ReadRequest::Workflow { workflow_id } => Err(McError::NotFound {
                    what: format!("workflow:{workflow_id}"),
                }),
                ReadRequest::Events { .. } => Ok(McResponse::Events(vec![])),
                ReadRequest::DoraMetrics(q) => Ok(McResponse::DoraMetrics(DoraMetricsView::empty(
                    q.owner_id,
                    q.project_alias,
                ))),
                ReadRequest::TocTelemetry(q) => Ok(McResponse::TocTelemetry(TocTelemetryView {
                    owner_id: q.owner_id.clone(),
                    project_alias: q.project_alias.clone(),
                    wip_aging: vec![],
                    authorization_gate_summary: TocAuthorizationGateSummaryView::empty(
                        q.owner_id,
                        q.project_alias,
                    ),
                    authorization_gate_dwell: vec![],
                    defect_escapes: vec![],
                })),
            }
        })
    }
}

#[test]
fn cli_rejects_bad_flags_and_missing_live_credentials() {
    let bad_flag = bin_cmd(env!("CARGO_BIN_EXE_forge-mcp-host"))
        .args(["--bogus"])
        .output()
        .unwrap();
    assert!(!bad_flag.status.success());

    let bad_http = bin_cmd(env!("CARGO_BIN_EXE_forge-mcp-host"))
        .args(["--http", "not-an-addr"])
        .output()
        .unwrap();
    assert!(!bad_http.status.success());

    let missing_live = bin_cmd(env!("CARGO_BIN_EXE_forge-mcp-host"))
        .env("FORGE_MCP_BACKEND", "live")
        .env_remove("FORGE_MCP_TOKEN_FILE")
        .env_remove("FORGE_MCP_PG_DSN")
        .args(["--http", "127.0.0.1:0"])
        .output()
        .unwrap();
    assert!(!missing_live.status.success());
}

#[tokio::test]
async fn live_port_writes_handle_success_failure_and_result_mismatch_over_loopback() {
    let url_ok = spawn_dispatch_server(
        "202 Accepted",
        json!({"event": {"kind": "work_submitted", "task_id": "task-123"}}).to_string(),
    );
    let port_ok = LivePort::new(None, url_ok, Some("secret".into()));
    let resp = port_ok
        .execute(McRequest::WorkSubmit(Box::new(WorkSubmit {
            project_alias: "homelab".into(),
            base_revision: "a".repeat(40),
            agent_profile: "codex".into(),
            prompt: "Fix bug".into(),
            acceptance_criteria: "cargo test".into(),
            idempotency_key: "k1".into(),
            workflow_policy_digest: "b".repeat(64),
        })))
        .await
        .unwrap();
    assert!(matches!(resp, McResponse::Submitted { ref task_id } if task_id == "task-123"));

    let url_cancel = spawn_dispatch_server(
        "200 OK",
        json!({"event": {"kind": "work_cancel_recorded"}}).to_string(),
    );
    let port_cancel = LivePort::new(None, url_cancel, Some("secret".into()));
    let resp = port_cancel
        .execute(McRequest::WorkCancel {
            project_alias: "homelab".into(),
            task_id: "task-123".into(),
            expected_revision: 1,
        })
        .await
        .unwrap();
    assert!(matches!(resp, McResponse::Cancelled { .. }));

    let url_mismatch = spawn_dispatch_server(
        "409 Conflict",
        json!({"event": {"kind": "work_failed", "code": "result_mismatch", "reason": "stale"}})
            .to_string(),
    );
    let port_mismatch = LivePort::new(None, url_mismatch, Some("secret".into()));
    let err = port_mismatch
        .execute(McRequest::Decide(Box::new(Decide {
            project_alias: "homelab".into(),
            task_id: "task-123".into(),
            expected_revision: 1,
            plan_attempt_id: "plan-1".into(),
            plan_sha256: "a".repeat(64),
            agent_profile: "codex".into(),
            approve: true,
            note: String::new(),
            idempotency_key: "d1".into(),
        })))
        .await
        .unwrap_err();
    assert!(err.to_string().contains("result_mismatch"));

    let url_err = spawn_dispatch_server(
        "400 Bad Request",
        json!({"error": "bad_request"}).to_string(),
    );
    let port_err = LivePort::new(None, url_err, Some("secret".into()));
    assert!(port_err
        .execute(McRequest::WorkCancel {
            project_alias: "homelab".into(),
            task_id: "t".into(),
            expected_revision: 1,
        })
        .await
        .is_err());

    let port_notok = LivePort::new(None, "http://127.0.0.1:1/v1".into(), None);
    assert!(port_notok
        .execute(McRequest::WorkCancel {
            project_alias: "homelab".into(),
            task_id: "t".into(),
            expected_revision: 1,
        })
        .await
        .is_err());

    let srv_stub = assemble_with_reads(HostBootConfig::default(), Arc::new(StubReads)).unwrap();
    let lease = srv_stub.acquire().unwrap();
    assert!(lease
        .execute(McRequest::EventsList { limit: 5 })
        .await
        .is_ok());

    let fake_srv = McpServer::new(Backend::Fake(FakePort));
    let _ = fake_srv.get_info();
    let _ = fake_srv.execute(McRequest::EventsList { limit: 1 }).await;
}

#[test]
fn boot_config_validation_and_registration_paths_work() {
    assert_eq!(GROUP_ID, "forge.mcp_host");
    let mut bad = HostBootConfig::default();
    bad.dispatch_url = "ftp://invalid".into();
    assert!(bad.validate().is_err());

    let mut bad2 = HostBootConfig::default();
    bad2.pg_dsn = Some("   ".into());
    assert!(bad2.validate().is_err());

    let mut empty_live = HostBootConfig::default();
    empty_live.pg_dsn = None;
    empty_live.token = None;
    assert!(assemble(empty_live).is_err());

    let _reg = register(HostBootConfig::default()).unwrap();
    let fake_factory = ServerRecipe.bind(Backend::Fake(FakePort));
    assert!(fake_factory.create().is_ok());
    let _ = Value::Null;
    let _ = forge_mcp::host::boot::LiveIoClient::new(LivePort::new(
        None,
        "http://127.0.0.1:1/v1".into(),
        None,
    ));
}

#[test]
fn cli_telemetry_subcommands_render_dora5_and_toc_views_and_reject_invalid_args() {
    let dora_json = bin_cmd(env!("CARGO_BIN_EXE_forge-mcp-host"))
        .env_remove("FORGE_MCP_PG_DSN")
        .env_remove("FORGE_MCP_BACKEND")
        .args([
            "dora-metrics",
            "--owner",
            "mission-control",
            "--project",
            "homelab",
            "--backend",
            "fake",
            "--format",
            "json",
        ])
        .output()
        .unwrap();
    assert!(
        dora_json.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&dora_json.stderr)
    );
    let parsed: Value = serde_json::from_slice(&dora_json.stdout).unwrap();
    assert_eq!(parsed["dora_metrics"]["deployment_count"], json!(2));
    assert_eq!(
        parsed["dora_metrics"]["change_fail_percentage"],
        json!(50.0)
    );

    let toc_open = bin_cmd(env!("CARGO_BIN_EXE_forge-mcp-host"))
        .env_remove("FORGE_MCP_PG_DSN")
        .env_remove("FORGE_MCP_BACKEND")
        .args([
            "toc-telemetry",
            "--owner",
            "mission-control",
            "--project",
            "homelab",
            "--open-only",
            "--backend",
            "fake",
            "--format",
            "json",
        ])
        .output()
        .unwrap();
    assert!(
        toc_open.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&toc_open.stderr)
    );
    let toc_val: Value = serde_json::from_slice(&toc_open.stdout).unwrap();
    assert_eq!(
        toc_val["toc_telemetry"]["authorization_gate_summary"]["open_gate_decisions"],
        json!(1)
    );
    assert_eq!(
        toc_val["toc_telemetry"]["authorization_gate_dwell"]
            .as_array()
            .unwrap()
            .len(),
        1
    );

    let dora_text = bin_cmd(env!("CARGO_BIN_EXE_forge-mcp-host"))
        .args([
            "dora-metrics",
            "--owner",
            "mission-control",
            "--project",
            "homelab",
            "--backend",
            "fake",
            "--format",
            "text",
        ])
        .output()
        .unwrap();
    assert!(dora_text.status.success());
    assert!(String::from_utf8_lossy(&dora_text.stdout).contains("DORA-5 (mission-control/homelab)"));

    let toc_text = bin_cmd(env!("CARGO_BIN_EXE_forge-mcp-host"))
        .args([
            "toc-telemetry",
            "--owner",
            "mission-control",
            "--project",
            "homelab",
            "--backend",
            "fake",
            "--format",
            "text",
        ])
        .output()
        .unwrap();
    assert!(toc_text.status.success());
    assert!(String::from_utf8_lossy(&toc_text.stdout).contains("TOC (mission-control/homelab)"));

    let bad_boundary = bin_cmd(env!("CARGO_BIN_EXE_forge-mcp-host"))
        .args([
            "dora-metrics",
            "--owner",
            "mission-control",
            "--project",
            "homelab",
            "--boundary",
            "root",
        ])
        .output()
        .unwrap();
    assert!(!bad_boundary.status.success());

    let missing_dsn = bin_cmd(env!("CARGO_BIN_EXE_forge-mcp-host"))
        .env_remove("FORGE_MCP_PG_DSN")
        .args([
            "toc-telemetry",
            "--owner",
            "mission-control",
            "--project",
            "homelab",
            "--backend",
            "live",
        ])
        .output()
        .unwrap();
    assert!(!missing_dsn.status.success());
}
