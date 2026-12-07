//! Offline integration coverage for `forge-ci-common` public surface (`codec`, `config`,
//! `emitter` over loopback TCP + in-process, `emit_tool`, `api::decode`).

use forge_ci_common::api::{decode, dispatch, handles, JenkinsDestination, MAX_REQUEST_BYTES};
use forge_ci_common::codec::{compute_hmac_sha256, translate_jenkins_webhook, verify_hmac_sha256};
use forge_ci_common::config::{load_jenkins_config, parse_jenkins_config};
use forge_ci_common::emit_tool;
use forge_ci_common::emitter::{
    request_id_valid, HttpDispatchJenkinsEmitter, InProcessJenkinsEmitter, JenkinsEmitService,
};
use forge_ci_common::events::{
    coerce_event_kind, JenkinsEventEmit, JenkinsEventEmitParams, JenkinsEventKind,
};
use forge_ci_common::store::JenkinsStoreError;
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::Duration;

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

fn unique_dir(prefix: &str) -> PathBuf {
    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!("{prefix}-{}-{id}", std::process::id()))
}

fn sample_event() -> JenkinsEventEmit {
    JenkinsEventEmit::create(JenkinsEventEmitParams {
        project_alias: "homelab".into(),
        jenkins_instance: "ci-main".into(),
        job_name: "homelab-ci/main".into(),
        delivery_id: "deliv-1".into(),
        event_kind: "build_completed".into(),
        occurred_at: "2026-12-05T12:00:00Z".into(),
        summary: "build passed".into(),
        build_number: Some(42),
        build_result: Some("success".into()),
        branch: Some("main".into()),
        commit_sha: Some("a".repeat(40)),
        ..Default::default()
    })
    .unwrap()
}

struct StubEmitSvc;
impl JenkinsEmitService for StubEmitSvc {
    fn emit(&mut self, event: &JenkinsEventEmit) -> Result<Value, JenkinsStoreError> {
        Ok(json!({ "accepted": true, "delivery_id": event.delivery_id }))
    }
}

#[test]
fn offline_codec_hmac_webhook_and_api_decode_cover_branches() {
    let secret = b"top-secret";
    let body = br#"{"name":"homelab-ci/main","url":"https://jenkins.example/job/homelab-ci/","build":{"full_url":"https://jenkins.example/job/homelab-ci/42/","number":42,"phase":"FINALIZED","status":"SUCCESS","scm":{"commit":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","branch":"origin/main"},"timestamp":1733400000000}}"#;
    let sig = compute_hmac_sha256(secret, body).unwrap();
    verify_hmac_sha256(secret, body, Some(&sig)).unwrap();
    assert!(verify_hmac_sha256(b"", body, Some(&sig)).is_err());
    assert!(verify_hmac_sha256(secret, b"", Some(&sig)).is_err());
    assert!(verify_hmac_sha256(secret, body, Some("bad")).is_err());
    assert!(verify_hmac_sha256(secret, body, Some(&format!("sha256={}", "0".repeat(64)))).is_err());

    let ev = translate_jenkins_webhook(
        body,
        "homelab",
        "ci-main",
        "https://jenkins.example",
        Some("deliv-hmac-1".into()),
        Some(&sig),
        Some(secret),
        None,
    )
    .unwrap();
    assert_eq!(ev.project_alias, "homelab");
    assert_eq!(ev.event_kind, JenkinsEventKind::BuildCompleted);

    assert!(handles("ci.jenkins.event.emit"));
    assert!(!handles("other.route"));
    assert_eq!(
        JenkinsDestination::parse("ci.jenkins.deliveries.list"),
        Some(JenkinsDestination::DeliveriesList)
    );
    assert_eq!(JenkinsDestination::Get.value(), "ci.jenkins.event.get");
    assert!(MAX_REQUEST_BYTES >= 16 * 1024);

    let emit_cmd = decode(
        JenkinsDestination::Emit,
        &json!({
            "project_alias": "homelab",
            "jenkins_instance": "ci-main",
            "job_name": "homelab-ci/main",
            "delivery_id": "deliv-2",
            "event_kind": "build_started",
            "occurred_at": "2026-12-05T12:00:00Z",
            "summary": "started",
            "build_number": 43
        }),
    )
    .unwrap();
    assert!(decode(
        JenkinsDestination::List,
        &json!({"project_alias": "homelab", "limit": 10, "after_sequence": 0}),
    )
    .is_ok());
    assert!(decode(
        JenkinsDestination::Get,
        &json!({"project_alias": "homelab", "event_id": "11111111-1111-4111-8111-111111111111"}),
    )
    .is_ok());
    assert!(decode(
        JenkinsDestination::DeliveriesList,
        &json!({"project_alias": "homelab", "limit": 5, "after_sequence": 0}),
    )
    .is_ok());
    assert!(dispatch(JenkinsDestination::Emit, "req-1", emit_cmd, None).is_err());
    assert_eq!(
        coerce_event_kind("build_started").unwrap(),
        JenkinsEventKind::BuildStarted
    );

    let cfg = parse_jenkins_config(&json!({
        "owner": "leonardo",
        "allowed_projects": ["homelab"],
        "allowed_instances": {
            "ci-main": {"origin": "https://jenkins.example", "hmac_secret_env": "JENKINS_SECRET"}
        },
        "allowed_jobs": {
            "homelab": ["homelab-ci/main"]
        },
        "consumers": [
            {"name": "observation", "handler": "observation", "enabled": true}
        ]
    }))
    .unwrap();
    assert_eq!(cfg.owner, "leonardo");
}

#[test]
fn offline_emitter_and_emit_tool_cover_branches() {
    let mut inp = InProcessJenkinsEmitter::new(StubEmitSvc);
    assert!(inp.emit(&sample_event(), Some("invalid id!")).is_err());
    assert!(inp.emit(&sample_event(), Some("req_ok-1")).is_ok());

    assert!(HttpDispatchJenkinsEmitter::new("tok", "evil.example", 8080, 2.0).is_err());
    assert!(HttpDispatchJenkinsEmitter::new("tok", "127.0.0.1", 0, 2.0).is_err());
    assert!(HttpDispatchJenkinsEmitter::new(" ", "127.0.0.1", 8080, 2.0).is_err());
    assert!(HttpDispatchJenkinsEmitter::new("tok", "127.0.0.1", 8080, 0.1).is_err());
    assert!(request_id_valid("req.1_a:b-c"));
    assert!(!request_id_valid("bad space"));

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let srv = thread::spawn(move || {
        for _ in 0..2 {
            let (mut sock, _) = listener.accept().unwrap();
            let _ = sock.set_read_timeout(Some(Duration::from_secs(2)));
            let mut req_bytes = Vec::new();
            let mut chunk = [0u8; 4096];
            let mut header_end = None;
            let mut content_len = 0usize;
            loop {
                match sock.read(&mut chunk) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        req_bytes.extend_from_slice(&chunk[..n]);
                        if header_end.is_none() {
                            if let Some(pos) = req_bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                                header_end = Some(pos + 4);
                                let head = String::from_utf8_lossy(&req_bytes[..pos]);
                                for line in head.lines() {
                                    if let Some((k, v)) = line.split_once(':') {
                                        if k.trim().eq_ignore_ascii_case("content-length") {
                                            content_len = v.trim().parse().unwrap_or(0);
                                        }
                                    }
                                }
                            }
                        }
                        if let Some(end) = header_end {
                            if req_bytes.len() >= end + content_len {
                                break;
                            }
                        }
                    }
                }
            }
            let req_text = String::from_utf8_lossy(&req_bytes);
            let req_id = req_text
                .lines()
                .find_map(|line| {
                    let (k, v) = line.split_once(':')?;
                    if k.trim().eq_ignore_ascii_case("forge-request-id") {
                        Some(v.trim().to_string())
                    } else {
                        None
                    }
                })
                .unwrap_or_default();
            let resp_body = json!({
                "protocol_version": 1,
                "event": {
                    "kind": "jenkins_event_emitted",
                    "request_id": req_id,
                    "accepted": true
                }
            })
            .to_string();
            let resp = format!(
                "HTTP/1.1 202 Accepted\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                resp_body.len()
            );
            let _ = sock.write_all(resp.as_bytes());
            let _ = sock.write_all(resp_body.as_bytes());
            let _ = sock.flush();
        }
    });

    let http_emitter = HttpDispatchJenkinsEmitter::new("tok-1", "127.0.0.1", port, 5.0).unwrap();
    let receipt = http_emitter.emit(&sample_event(), None).unwrap();
    assert_eq!(receipt["accepted"], json!(true));

    let dir = unique_dir("forge-jk-tool");
    std::fs::create_dir_all(&dir).unwrap();
    let cfg_path = dir.join("cfg.json");
    let payload_path = dir.join("hook.json");
    let secret_path = dir.join("secret");
    let token_path = dir.join("token");
    std::fs::write(
        &cfg_path,
        json!({
            "owner": "leonardo",
            "allowed_projects": ["homelab"],
            "allowed_instances": {"ci-main": {"origin": "https://jenkins.example"}},
            "allowed_jobs": {"homelab": ["homelab-ci/main"]},
            "consumers": [{"name": "observation", "handler": "observation", "enabled": true}]
        })
        .to_string(),
    )
    .unwrap();
    let raw_hook = br#"{"name":"homelab-ci/main","url":"https://jenkins.example/job/homelab-ci/","build":{"number":42,"phase":"FINALIZED","status":"SUCCESS","timestamp":1733400000000}}"#;
    std::fs::write(&payload_path, raw_hook).unwrap();
    std::fs::write(&secret_path, b"hmac-secret\n").unwrap();
    std::fs::write(&token_path, b"runner-token\n").unwrap();
    let sig = compute_hmac_sha256(b"hmac-secret", raw_hook).unwrap();

    let (pcode, pout, _) = emit_tool::execute(
        &[
            "--action".into(),
            "preview".into(),
            "--config".into(),
            cfg_path.display().to_string(),
            "--project".into(),
            "homelab".into(),
            "--instance".into(),
            "ci-main".into(),
            "--payload-file".into(),
            payload_path.display().to_string(),
            "--delivery-id".into(),
            "deliv-prev-1".into(),
            "--hmac-secret-file".into(),
            secret_path.display().to_string(),
            "--signature".into(),
            sig,
        ],
        &|_| None,
    );
    assert_eq!(pcode, 0);
    assert!(pout.contains("preview"));

    let (ecode, eout, _) = emit_tool::execute(
        &[
            "--action".into(),
            "emit".into(),
            "--origin".into(),
            "https://jenkins.example".into(),
            "--project".into(),
            "homelab".into(),
            "--instance".into(),
            "ci-main".into(),
            "--payload-file".into(),
            payload_path.display().to_string(),
            "--delivery-id".into(),
            "deliv-emit-1".into(),
            "--runner-host".into(),
            "127.0.0.1".into(),
            "--runner-port".into(),
            port.to_string(),
            "--token-file".into(),
            token_path.display().to_string(),
        ],
        &|_| None,
    );
    assert_eq!(ecode, 0);
    assert!(eout.contains("emit"));
    let _ = srv.join();

    let (bad_code, _, _) = emit_tool::execute(&["--unknown".into()], &|_| None);
    assert_eq!(bad_code, 2);
    assert!(load_jenkins_config(None).unwrap().is_none());
    assert!(load_jenkins_config(Some("relative.json")).is_err());
    assert!(load_jenkins_config(Some(cfg_path.to_str().unwrap()))
        .unwrap()
        .is_some());

    let _ = std::fs::remove_dir_all(&dir);
}
