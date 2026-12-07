//! Batch 2 offline tests for `portal-release-actor` (`system.rs` PortalProbe + command wrappers,
//! `config.rs` parsers & canonicalization).

use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use serde_json::json;

use crate::portal_release_actor::config::{canonical, decode, main_checks, safe_relative, sha};
use crate::portal_release_actor::system::{call_request, portal_probe_factory, run_command_with};

fn read_http_request(stream: &mut std::net::TcpStream) -> String {
    let mut buf = Vec::new();
    let mut tmp = [0u8; 2048];
    loop {
        match stream.read(&mut tmp) {
            Ok(0) => break,
            Ok(n) => {
                buf.extend_from_slice(&tmp[..n]);
                let raw = String::from_utf8_lossy(&buf);
                if let Some(hdr_end) = raw.find("\r\n\r\n") {
                    let headers = &raw[..hdr_end];
                    let content_len: usize = headers
                        .lines()
                        .find_map(|l| {
                            let (k, v) = l.split_once(':')?;
                            k.trim()
                                .eq_ignore_ascii_case("content-length")
                                .then(|| v.trim().parse().ok())?
                        })
                        .unwrap_or(0);
                    if buf.len() >= hdr_end + 4 + content_len {
                        break;
                    }
                }
            }
            Err(_) => break,
        }
    }
    String::from_utf8_lossy(&buf).into_owned()
}

#[test]
fn portal_probe_drives_full_loopback_handshake_and_negative_admission() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_srv = Arc::clone(&stop);

    let asset_bytes: Vec<(&str, Vec<u8>)> = crate::portal_release_actor::config::CORE
        .iter()
        .map(|name| (*name, format!("/* {name} */").into_bytes()))
        .collect();
    let mut inv_obj = serde_json::Map::new();
    for (name, bytes) in &asset_bytes {
        inv_obj.insert(format!("assets/{name}"), json!({"sha256": sha(bytes)}));
    }
    let inventory = serde_json::Value::Object(inv_obj);

    let srv_assets: Vec<(String, Vec<u8>)> = asset_bytes
        .iter()
        .map(|(n, b)| (format!("/{n}"), b.clone()))
        .collect();

    let handle = std::thread::spawn(move || {
        while !stop_srv.load(Ordering::Relaxed) {
            let Ok((mut stream, _)) = listener.accept() else {
                break;
            };
            let req = read_http_request(&mut stream);
            let mut lines = req.lines();
            let first = lines.next().unwrap_or("");
            let path = first.split_whitespace().nth(1).unwrap_or("");
            if path == "__stop__" {
                break;
            }
            if let Some((_, body)) = srv_assets.iter().find(|(p, _)| p == path) {
                let hdr = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", body.len());
                let _ = stream.write_all(hdr.as_bytes());
                let _ = stream.write_all(body);
                continue;
            }
            if path == "/forge/v1/dispatch" {
                let hdr_end = req.find("\r\n\r\n").unwrap_or(req.len());
                let hdrs = &req[..hdr_end];
                let body_str = &req[(hdr_end + 4).min(req.len())..];
                let parsed: serde_json::Value = serde_json::from_str(body_str).unwrap_or(json!({}));
                let req_id = parsed["request_id"].as_str().unwrap_or("");
                let dest = hdrs
                    .lines()
                    .find_map(|l| {
                        l.split_once(':').and_then(|(k, v)| {
                            k.trim()
                                .eq_ignore_ascii_case("forge-destination")
                                .then(|| v.trim())
                        })
                    })
                    .unwrap_or("");
                let origin = hdrs
                    .lines()
                    .find_map(|l| {
                        l.split_once(':').and_then(|(k, v)| {
                            k.trim().eq_ignore_ascii_case("origin").then(|| v.trim())
                        })
                    })
                    .unwrap_or("");
                let host = hdrs
                    .lines()
                    .find_map(|l| {
                        l.split_once(':').and_then(|(k, v)| {
                            k.trim().eq_ignore_ascii_case("host").then(|| v.trim())
                        })
                    })
                    .unwrap_or("");
                let csrf = hdrs.lines().find_map(|l| {
                    l.split_once(':').and_then(|(k, v)| {
                        k.trim()
                            .eq_ignore_ascii_case("forge-csrf")
                            .then(|| v.trim())
                    })
                });
                if dest == "ui.session.resume" {
                    let payload = json!({
                        "protocol_version": 1,
                        "csrf": "csrf_token_abc123",
                        "event": {"kind": "paired", "request_id": req_id},
                    })
                    .to_string();
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nSet-Cookie: forge_ui=sess_123_abc; HttpOnly; Secure; SameSite=Strict; Path=/forge/v1/dispatch\r\nContent-Length: {}\r\n\r\n{}",
                        payload.len(),
                        payload
                    );
                    let _ = stream.write_all(resp.as_bytes());
                } else if origin != "https://portal.thedevex.com" || host != "portal.thedevex.com" {
                    let _ = stream
                        .write_all(b"HTTP/1.1 400 Bad Request\r\nContent-Length: 2\r\n\r\n{}");
                } else if csrf != Some("csrf_token_abc123") {
                    let _ = stream
                        .write_all(b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 2\r\n\r\n{}");
                } else {
                    let payload = json!({
                        "protocol_version": 1,
                        "event": {
                            "kind": "work_catalog",
                            "request_id": req_id,
                            "projects": [{"alias": "homelab"}],
                        }
                    })
                    .to_string();
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{}",
                        payload.len(),
                        payload
                    );
                    let _ = stream.write_all(resp.as_bytes());
                }
            }
        }
    });

    let factory = portal_probe_factory();
    let mut bad_origin = factory("http://wrong.example", port as u32);
    assert!(bad_origin.check(&inventory, "homelab").is_err());

    let mut probe = factory("https://portal.thedevex.com", port as u32);
    let outcome = probe.check(&inventory, "homelab").unwrap();
    assert_eq!(outcome["resume"], json!(true));
    assert_eq!(outcome["work_catalog"], json!(true));
    assert_eq!(outcome["negative_admission"], json!(4));

    assert!(probe.check(&inventory, "missing_project").is_err());

    stop.store(true, Ordering::Relaxed);
    if let Ok(mut s) = std::net::TcpStream::connect(("127.0.0.1", port)) {
        let _ = s.write_all(b"GET /__stop__ HTTP/1.1\r\n\r\n");
    }
    let _ = handle.join();
}

#[test]
fn portal_config_and_command_helpers_cover_validation_edges() {
    assert!(!main_checks().is_empty());
    assert!(call_request(&[], -1.0, None).is_err());
    let req = call_request(&["echo".into()], 5.0, Some(b"hi")).unwrap();
    assert_eq!(req.argv, vec!["echo".to_string()]);

    let mem = forge_clients::process::SystemProcessClient::default();
    assert!(run_command_with(&mem, &["/bin/echo".into(), "ok".into()], 5.0, None).is_ok());

    let val = decode(br#"{"a":"line\n\t\\","b":true}"#).unwrap();
    assert!(!canonical(&val).is_empty());
    assert!(decode(br#"{"a":1,"a":2}"#).is_err());
    assert!(safe_relative(&json!("assets/app.wasm")).is_ok());
    assert!(safe_relative(&json!("../escape")).is_err());
    assert!(safe_relative(&json!("/abs")).is_err());
}
