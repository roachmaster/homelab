#![cfg(feature = "http")]
//! Q17 Slice 4 behavioral tests for `forge_doc_tools::design_forge` HTTP adapter (`UreqLlmClient`)
//! and `forge-design-forge` CLI binary (feature-gated on `http`).

use forge_core::io_client::IoClient;
use forge_doc_tools::design_forge::{
    ChatMessage, LlmError, LlmRequest, LlmResponse, UreqLlmClient,
};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::Duration;

static NEXT: AtomicU64 = AtomicU64::new(1);

fn df_cmd() -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_forge-design-forge"));
    cmd.stdin(Stdio::null());
    if let Ok(p) = std::env::var("LLVM_PROFILE_FILE") {
        cmd.env("LLVM_PROFILE_FILE", p);
    }
    cmd
}

#[test]
fn ureq_llm_client_covers_completion_protocol_errors_transport_errors_and_slot_erase() {
    // Error Display coverage
    assert!(LlmError::Timeout { elapsed_secs: 1.5 }.to_string().contains("timed out"));
    assert!(LlmError::Transport("conn".into()).to_string().contains("transport"));
    assert!(LlmError::Protocol("bad".into()).to_string().contains("protocol"));

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();

    let responses: Vec<(u16, String)> = vec![
        // 1. Valid completion
        (
            200,
            r#"{"choices":[{"message":{"content":"pub fn ok() {}"},"finish_reason":"stop"}]}"#
                .into(),
        ),
        // 2. Non-200 HTTP error
        (503, "model busy".into()),
        // 3. Invalid JSON body
        (200, "{not-json".into()),
        // 4. Missing choices[0]
        (200, r#"{"choices":[]}"#.into()),
        // 5. Missing choices[0].message.content
        (200, r#"{"choices":[{"message":{}}]}"#.into()),
        // 6. EraseSlot 200 OK
        (200, r#"{"erased":true}"#.into()),
    ];

    let srv = thread::spawn(move || {
        for (status, body) in responses {
            let (mut stream, _) = listener.accept().unwrap();
            let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
            let mut buf = [0u8; 4096];
            let _ = stream.read(&mut buf);
            let resp = format!(
                "HTTP/1.1 {status} Status\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(resp.as_bytes()).unwrap();
        }
    });

    let client = UreqLlmClient;
    let chat_url = format!("http://127.0.0.1:{port}/v1/chat/completions");
    let mk_req = |url: String| LlmRequest::ChatCompletion {
        url,
        model: "qwen-test".into(),
        messages: vec![ChatMessage {
            role: "user".into(),
            content: "hello".into(),
        }],
        temperature: 0.0,
        max_tokens: 64,
        timeout_secs: 5,
    };

    // 1. Valid completion
    let ok = client.execute(mk_req(chat_url.clone())).expect("ok completion");
    match ok {
        LlmResponse::Completion {
            content,
            finish_reason,
            ..
        } => {
            assert_eq!(content, "pub fn ok() {}");
            assert_eq!(finish_reason.as_deref(), Some("stop"));
        }
        other => panic!("unexpected: {other:?}"),
    }

    // 2. HTTP 503 -> Transport error
    assert!(matches!(
        client.execute(mk_req(chat_url.clone())),
        Err(LlmError::Transport(msg)) if msg.contains("503")
    ));
    // 3. Invalid JSON -> Protocol error
    assert!(matches!(
        client.execute(mk_req(chat_url.clone())),
        Err(LlmError::Protocol(msg)) if msg.contains("invalid JSON")
    ));
    // 4. Missing choices[0] -> Protocol error
    assert!(matches!(
        client.execute(mk_req(chat_url.clone())),
        Err(LlmError::Protocol(msg)) if msg.contains("choices[0]")
    ));
    // 5. Missing content -> Protocol error
    assert!(matches!(
        client.execute(mk_req(chat_url)),
        Err(LlmError::Protocol(msg)) if msg.contains("content")
    ));

    // 6. EraseSlot success
    let erased = client
        .execute(LlmRequest::EraseSlot {
            slots_url: format!("http://127.0.0.1:{port}/slots/"),
            timeout_secs: 5,
        })
        .expect("slot erased");
    assert!(matches!(
        erased,
        LlmResponse::SlotErased {
            http_status: Some(200),
            ..
        }
    ));
    srv.join().unwrap();

    // 7. Unreachable transport error for ChatCompletion & graceful SlotErased(None) for EraseSlot
    assert!(matches!(
        client.execute(mk_req("http://127.0.0.1:1/v1/chat/completions".into())),
        Err(LlmError::Transport(_))
    ));
    let unreachable_slot = client
        .execute(LlmRequest::EraseSlot {
            slots_url: "http://127.0.0.1:1/slots".into(),
            timeout_secs: 2,
        })
        .expect("unreachable slot erase returns SlotErased(None)");
    assert!(matches!(
        unreachable_slot,
        LlmResponse::SlotErased {
            http_status: None,
            ..
        }
    ));
}

#[test]
fn forge_design_forge_cli_covers_help_assemble_and_argument_validation() {
    let seq = NEXT.fetch_add(1, Ordering::Relaxed);
    let root = std::env::temp_dir().join(format!("q17-df-cli-{}-{seq}", std::process::id()));
    let store = root.join("design");
    let out = root.join("out");
    std::fs::create_dir_all(&store).unwrap();
    std::fs::create_dir_all(&out).unwrap();

    std::fs::write(store.join("rules.json"), r#"{"rules":["Pure Rust."]}"#).unwrap();
    std::fs::write(store.join("glossary.json"), r#"{"Widget":"A component"}"#).unwrap();
    std::fs::write(
        store.join("widget.json"),
        r#"{
            "id":"widget","kind":"struct","file":"widget.rs",
            "summary":"A minimal widget",
            "responsibilities":["Render label"],
            "invariants":["Label is non-empty"],
            "glossary":["Widget"],
            "signature":"pub struct Widget(pub String);"
        }"#,
    )
    .unwrap();

    // 1. No args & --help print usage and succeed
    for args in [vec![], vec!["--help"], vec!["-h"]] {
        let res = df_cmd().args(&args).output().unwrap();
        assert!(res.status.success());
        assert!(String::from_utf8_lossy(&res.stdout).contains("forge-design-forge assemble"));
    }

    // 2. assemble succeeds on temp store and prints packet + approx tokens
    let asm = df_cmd()
        .args(["assemble", "widget", "--store", store.to_str().unwrap()])
        .env("DF_MAX_TOKENS", "2048")
        .output()
        .unwrap();
    assert!(
        asm.status.success(),
        "assemble failed: {}",
        String::from_utf8_lossy(&asm.stderr)
    );
    assert!(String::from_utf8_lossy(&asm.stdout).contains("Widget"));
    assert!(String::from_utf8_lossy(&asm.stderr).contains("approx tokens:"));

    // 3. CLI error paths: missing flag value, bad DF_MAX_TOKENS, missing target, missing repair args, unknown subcommand
    for (args, env_override) in [
        (vec!["assemble", "--store"], None),
        (vec!["assemble", "widget", "--out"], None),
        (vec!["assemble"], None),
        (vec!["repair", "widget"], None),
        (vec!["unknown-subcmd"], None),
        (
            vec!["assemble", "widget", "--store", store.to_str().unwrap()],
            Some(("DF_MAX_TOKENS", "not-a-number")),
        ),
    ] {
        let mut cmd = df_cmd();
        cmd.args(&args);
        if let Some((k, v)) = env_override {
            cmd.env(k, v);
        }
        let res = cmd.output().unwrap();
        assert!(!res.status.success(), "expected failure for {args:?}");
    }

    let _ = std::fs::remove_dir_all(&root);
}
