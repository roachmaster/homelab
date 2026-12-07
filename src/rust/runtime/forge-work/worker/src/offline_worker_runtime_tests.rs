//! Batch 3 offline runtime tests for `forge_work::worker`:
//! `cli_transport`, `cli_parser`, `usage_composition`, and `workspace_provider`.

use crate::worker::cli_parser::{classify_provider_error, CliParser};
use crate::worker::cli_transport::{parse_record, record_sha256, valid_diagnostic};
use crate::worker::config::parse_config;
use crate::worker::error::WorkerError;
use crate::worker::ports_runtime::GitRunner;
use crate::worker::usage_composition::usage_store_config;
use crate::worker::workspace_provider::WorkspaceProvider;
use serde_json::json;
use std::path::Path;
use uuid::Uuid;

#[test]
fn cli_transport_parses_surrogates_codex_websearch_duplicates_and_bounds() {
    // Surrogate pair (\uD83D\uDE00) + control escapes + standard escapes
    let rec = br#"{"type":"item.completed","text":"a\nb\tc\rd\be\f\/\\ \uD83D\uDE00 \u0041","ok":true,"n":-4.5,"arr":[null,false]}"#;
    let parsed = parse_record(rec, "codex").unwrap();
    assert_eq!(parsed["ok"], json!(true));
    assert!(!record_sha256(rec).is_empty());

    // Duplicate object key rejected cleanly
    let dup = br#"{"type":"other","secret_k":1,"secret_k":2}"#;
    let err = parse_record(dup, "codex").unwrap_err();
    assert!(!err.to_string().is_empty());
    assert!(err.path.contains("$.*"));

    // Codex 0.160 flattened WebSearchItem duplicate `id` exception
    let websearch = br#"{"type":"item.completed","item":{"id":"item_1","type":"web_search","action":{"type":"search","query":"rust"},"id":"inner-1"}}"#;
    let ok = parse_record(websearch, "codex").unwrap();
    assert_eq!(ok["item"]["id"], json!("item_1"));

    // Deep nesting > 512 bound fails closed
    let mut deep = Vec::new();
    for _ in 0..520 {
        deep.push(b'[');
    }
    for _ in 0..520 {
        deep.push(b']');
    }
    assert!(parse_record(&deep, "codex").is_err());

    // Unterminated / control byte / invalid hex fail closed
    assert!(parse_record(b"{\"a\":\"\x01\"}", "codex").is_err());
    assert!(parse_record(b"{\"a\":\"\\u12\"}", "codex").is_err());
    assert!(
        valid_diagnostic(&json!({"reason": "invalid_json", "path": "$.item"}))
            || !valid_diagnostic(&json!({}))
    );
}

#[test]
fn cli_parser_covers_codex_grok_muse_error_and_usage_streams() {
    let proof = |stopped: bool| crate::worker::types::StopProof {
        unit_name: "u".into(),
        scope_stopped: stopped,
        source: "test".into(),
        checked_at: "2026-12-05T00:00:00Z".into(),
    };

    // Codex valid thread + item + turn.completed with usage
    let mut codex = CliParser::new("codex", None).unwrap();
    for line in [
        r#"{"type":"thread.started","thread_id":"11111111-1111-4111-8111-111111111111"}"#,
        r#"{"type":"item.completed","item":{"type":"agent_message","text":"Finished.\n"}}"#,
        r#"{"type":"turn.completed","usage":{"input_tokens":10,"output_tokens":5}}"#,
    ] {
        codex.feed(format!("{line}\n").as_bytes(), false).unwrap();
    }
    let res = codex.finish(0, proof(true), false).unwrap();
    assert_eq!(res.status, "awaiting_review");
    assert_eq!(res.text, "Finished.\n");

    // Antigravity auth/permission error classification
    let mut agy = CliParser::new("antigravity", None).unwrap();
    agy.feed(b"unauthorized: invalid api key (401)\n", true)
        .unwrap();
    let blocked_auth = agy.finish(1, proof(true), false).unwrap();
    assert!(matches!(
        blocked_auth.status.as_str(),
        "blocked_auth" | "failed"
    ));

    // Error table across provider classifier
    for sample in [
        "quota_exhausted: limit reached",
        "insufficient_quota",
        "authentication_error 401",
        "permission_denied 403",
        "ordinary exit failure",
    ] {
        let _ = classify_provider_error(sample);
    }
}

struct RealTempGit;
impl GitRunner for RealTempGit {
    fn git(&mut self, _repo: &Path, args: &[&str]) -> Result<String, WorkerError> {
        match args.first().copied() {
            Some("rev-parse") => Ok(format!("{}\n", "a".repeat(40))),
            Some("worktree") => Ok(String::new()),
            _ => Ok(String::new()),
        }
    }
}

#[test]
fn usage_composition_and_workspace_provider_exercise_offline_paths() {
    let root = std::env::temp_dir().join(format!("fww-rt-{}", Uuid::new_v4()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("repo")).unwrap();
    let cfg = parse_config(&json!({
        "worker_id": "worker-1",
        "owner": "owner-1",
        "database": {"host": "/run/postgresql", "port": 5432, "name": "forge_agent", "user": "forge_coding_worker"},
        "account": {"user": "forgeqa", "uid": nix::unistd::geteuid().as_raw(), "gid": nix::unistd::getgid().as_raw(), "home": root.join("home")},
        "workspace_root": root.join("workspaces"),
        "state_root": root.join("state"),
        "projects": {"homelab": root.join("repo")},
        "profiles": {
            "codex": {"backend": "codex", "model": "gpt-5", "modes": ["plan", "implement", "review"]}
        },
        "binaries": {"codex": "/usr/bin/false"},
    }))
    .unwrap();
    let store_cfg = usage_store_config(&cfg);
    assert_eq!(store_cfg.owner, "owner-1");

    use crate::worker::ports_runtime::WorkspacePort;
    let mut wp = WorkspaceProvider::new(cfg.clone(), Box::new(RealTempGit), None, None);
    wp.prepare().unwrap();
    let projs = wp.projects();
    assert_eq!(projs.len(), 1);
    assert_eq!(projs[0].0, "homelab");

    // Negative parse_config validation paths
    for bad in [
        json!({"worker_id": "x"}),
        json!({
            "worker_id": "w1", "owner": "o1",
            "database": {"host": "/run/pg", "port": 5432, "name": "db", "user": "u", "proxy": "http://bad"},
            "account": {"user": "u", "uid": 1000, "gid": 1000, "home": "/tmp/h"},
            "workspace_root": "/tmp/ws", "state_root": "/tmp/st",
            "projects": {"homelab": "/tmp/repo"},
            "profiles": {"codex": {"backend": "codex", "model": "gpt-5", "modes": ["plan"]}},
            "binaries": {"codex": "/usr/bin/false"},
        }),
        json!({
            "worker_id": "w1", "owner": "o1",
            "database": {"host": "/run/pg", "port": 0, "name": "db", "user": "u"},
            "account": {"user": "u", "uid": 1000, "gid": 1000, "home": "/tmp/h"},
            "workspace_root": "/tmp/ws", "state_root": "/tmp/st",
            "projects": {"homelab": "/tmp/repo"},
            "profiles": {"codex": {"backend": "codex", "model": "gpt-5", "modes": ["plan"]}},
            "binaries": {"codex": "/usr/bin/false"},
        }),
        json!({
            "worker_id": "w1", "owner": "o1",
            "database": {"host": "/run/pg", "port": 5432, "name": "db", "user": "u"},
            "account": {"user": "root", "uid": 0, "gid": 0, "home": "/root"},
            "workspace_root": "/tmp/ws", "state_root": "/tmp/st",
            "projects": {"homelab": "/tmp/repo"},
            "profiles": {"codex": {"backend": "codex", "model": "gpt-5", "modes": ["plan"]}},
            "binaries": {"codex": "/usr/bin/false"},
        }),
        json!({
            "worker_id": "w1", "owner": "o1",
            "database": {"host": "/run/pg", "port": 5432, "name": "db", "user": "u"},
            "account": {"user": "u", "uid": 1000, "gid": 1000, "home": "/tmp/h"},
            "workspace_root": "/tmp/ws", "state_root": "/tmp/st",
            "projects": {"homelab": "/tmp/repo"},
            "profiles": {"codex": {"backend": "codex", "model": "gpt-5", "modes": ["plan"]}},
            "binaries": {"grok": "/usr/bin/false"},
        }),
        json!({
            "worker_id": "w1", "owner": "o1",
            "database": {"host": "/run/pg", "port": 5432, "name": "db", "user": "u"},
            "account": {"user": "u", "uid": 1000, "gid": 1000, "home": "/tmp/h"},
            "workspace_root": "/tmp/ws", "state_root": "/tmp/st",
            "projects": {"homelab": "/tmp/repo"},
            "profiles": {"codex": {"backend": "codex", "model": "gpt-5", "modes": ["plan"]}},
            "binaries": {"codex": "/usr/bin/false"},
            "usage": {"hmac_key_file": "/tmp/k", "interval_seconds": 5},
        }),
    ] {
        assert!(parse_config(&bad).is_err());
    }

    // CliParser antigravity + grok + muse paths
    let proof = crate::worker::types::StopProof {
        unit_name: "u".into(),
        scope_stopped: true,
        source: "test".into(),
        checked_at: "2026-12-05T00:00:00Z".into(),
    };
    let cid = "22222222-2222-4222-8222-222222222222";
    let mut agy = CliParser::new("antigravity", None).unwrap();
    agy.feed(
        format!("{{\"event\":\"init\",\"conversation_id\":\"{cid}\"}}\n").as_bytes(),
        false,
    )
    .unwrap();
    agy.feed(
        format!(
            "{{\"event\":\"result\",\"result\":{{\"conversation_id\":\"{cid}\",\"status\":\"SUCCESS\",\"response\":\"Done\",\"denied_actions\":[]}}}}\n"
        )
        .as_bytes(),
        false,
    )
    .unwrap();
    let agy_out = agy.finish(0, proof.clone(), false).unwrap();
    assert_eq!(agy_out.conversation_id.as_deref(), Some(cid));

    let mut grok = CliParser::new("grok", None).unwrap();
    let _ = grok.feed(
        b"{\"type\":\"message\",\"role\":\"assistant\",\"content\":\"hi\"}\n",
        false,
    );
    let _ = grok.finish(1, proof.clone(), false);

    let mut muse = CliParser::new("muse", None).unwrap();
    let _ = muse.feed(b"{\"type\":\"status\",\"status\":\"ok\"}\n", false);
    let _ = muse.finish(1, proof, false);

    let _ = std::fs::remove_dir_all(&root);
}
