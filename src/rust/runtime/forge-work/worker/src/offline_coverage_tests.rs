//! Offline coverage tests for `provider_auth`, `external_identity`,
//! `provider_events`, `usage_composition`, and `workspace_provider`.

use std::path::PathBuf;

use serde_json::{json, Value};
use uuid::Uuid;

use crate::worker::config::parse_config;
use crate::worker::config_profile::AccountConfig;
use crate::worker::contexts::sha256_hex;
use crate::worker::external_identity::validate_content_identity;
use crate::worker::policy::canonical_json;
use crate::worker::provider_auth::{
    stage_grok_auth, stage_muse_auth, validate_grok_project_subset,
};
use crate::worker::provider_events::{GrokEvents, MuseEvents};
use crate::worker::usage_composition::{adapter_versions, usage_process_ports, usage_store_config};
use crate::worker::workspace_provider::linked_candidate_input;
use crate::worker::Lease;

fn temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("forge-ww-{label}-{}", Uuid::new_v4()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn provider_auth_validates_project_subset_and_stages_auth_offline() {
    use std::os::unix::fs::PermissionsExt;

    let root = temp_dir("auth");
    let ws = root.join("workspace");
    std::fs::create_dir_all(ws.join(".grok")).unwrap();
    assert!(validate_grok_project_subset(&ws).is_ok());

    // Forbidden executable config files fail closed
    std::fs::write(ws.join(".envrc"), b"export X=1").unwrap();
    assert!(validate_grok_project_subset(&ws).is_err());
    std::fs::remove_file(ws.join(".envrc")).unwrap();

    // Non-directory root or non-directory .grok config fails
    let file_path = root.join("not-a-dir");
    std::fs::write(&file_path, b"x").unwrap();
    assert!(validate_grok_project_subset(&file_path).is_err());

    let uid = nix::unistd::geteuid().as_raw();
    let gid = nix::unistd::getegid().as_raw();
    let home = root.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let acct = AccountConfig {
        user: "worker".into(),
        uid,
        gid,
        home: home.clone(),
    };
    let dest = root.join("staged");
    std::fs::create_dir_all(&dest).unwrap();

    // Missing .grok / .config/muse -> Ok(None)
    assert!(stage_grok_auth(&acct, &dest.join("grok-auth.json"))
        .unwrap()
        .is_none());
    assert!(stage_muse_auth(&acct, &dest.join("muse-auth.json"))
        .unwrap()
        .is_none());

    // Valid private auth.json stages & cleans up cleanly
    let grok_home = home.join(".grok");
    std::fs::create_dir_all(&grok_home).unwrap();
    std::fs::set_permissions(&grok_home, std::fs::Permissions::from_mode(0o700)).unwrap();
    let grok_auth = grok_home.join("auth.json");
    std::fs::write(&grok_auth, b"{\"token\":\"secret\"}").unwrap();
    std::fs::set_permissions(&grok_auth, std::fs::Permissions::from_mode(0o600)).unwrap();
    let mut lease = stage_grok_auth(&acct, &dest.join("grok-auth.json"))
        .unwrap()
        .expect("staged grok");
    assert!(lease.cleanup());
    lease.close();

    // Muse stages from ~/.config/muse/auth.json
    let cfg_dir = home.join(".config");
    let muse_dir = cfg_dir.join("muse");
    std::fs::create_dir_all(&muse_dir).unwrap();
    std::fs::set_permissions(&cfg_dir, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::set_permissions(&muse_dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    let muse_auth = muse_dir.join("auth.json");
    std::fs::write(&muse_auth, b"{\"token\":\"muse\"}").unwrap();
    std::fs::set_permissions(&muse_auth, std::fs::Permissions::from_mode(0o600)).unwrap();
    let mut mlease = stage_muse_auth(&acct, &dest.join("muse-auth.json"))
        .unwrap()
        .expect("staged muse");
    assert!(mlease.cleanup());
    mlease.close();

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn worker_external_identity_validates_and_rejects_drift() {
    let policy_env = json!({
        "domain": "forge.verification-policy",
        "version": 1,
        "policy": {"checks": ["ci"], "strict": true},
    });
    let policy_sha = sha256_hex(canonical_json(&policy_env).as_bytes());
    let art_sha = "a".repeat(64);
    let base_sha = "b".repeat(64);
    let man_sha = "c".repeat(64);
    let gen_id = Uuid::from_u128(0x123456789abcdef);

    let vdoc = json!({
        "domain": "forge.verification",
        "version": 1,
        "artifact_id": art_sha,
        "policy_sha256": policy_sha,
        "generation": gen_id.to_string(),
    });
    let vid = sha256_hex(canonical_json(&vdoc).as_bytes());

    let valid = json!({
        "version": 1,
        "artifact_id": art_sha,
        "base_artifact_id": base_sha,
        "policy": policy_env,
        "verification": vdoc,
        "verification_id": vid,
        "manifest_sha256": man_sha,
    });
    assert_eq!(validate_content_identity(&valid).unwrap(), valid);

    // UUIDv5 form also validates
    let v5 = Uuid::new_v5(
        &gen_id,
        format!("forge.verification:1:{art_sha}:{policy_sha}").as_bytes(),
    );
    let mut with_v5 = valid.clone();
    with_v5["verification_id"] = json!(v5.to_string());
    assert!(validate_content_identity(&with_v5).is_ok());

    // Tampered digest or missing field fails closed
    let mut bad = valid.clone();
    bad["artifact_id"] = json!("d".repeat(64));
    assert!(validate_content_identity(&bad).is_err());
    assert!(validate_content_identity(&json!({"version": 1})).is_err());
}

#[test]
fn provider_events_grok_and_muse_state_machines_cover_terminal_and_usage_paths() {
    let mut grok = GrokEvents::new(None);
    grok.record(&json!({"type": "text", "data": "hello "}))
        .unwrap();
    grok.record(&json!({"type": "tool_call"})).unwrap();
    grok.record(&json!({"type": "auto_compact_v1"})).unwrap();
    grok.record(&json!({
        "type": "end",
        "sessionId": Uuid::from_u128(0x8881).to_string(),
        "requestId": "req-1",
        "cwd": crate::worker::cli_argv::CHILD_WORKSPACE,
        "stopReason": "end_turn",
        "usage": {
            "input_tokens": 10,
            "cache_read_input_tokens": 2,
            "cache_creation_input_tokens": 0,
            "output_tokens": 5,
            "total_tokens": 17,
        }
    }))
    .unwrap();
    assert!(grok.complete);
    assert!(grok.usage.is_some());
    assert!(grok
        .record(&json!({"type": "text", "data": "late"}))
        .is_err());

    let mut grok_err = GrokEvents::new(None);
    grok_err
        .record(&json!({
            "type": "error",
            "message": "cancelled",
            "stopReason": "cancelled",
        }))
        .unwrap();
    assert!(grok_err.cancelled);

    assert!(GrokEvents::usage(Some(&json!({
        "input_tokens": 10,
        "cache_read_input_tokens": 0,
        "cache_creation_input_tokens": 0,
        "output_tokens": 5,
        "total_tokens": 999,
    })))
    .is_err());

    // Muse stream lifecycle
    let sid = Uuid::from_u128(0x901).to_string();
    let rid = Uuid::from_u128(0x902).to_string();
    let base_ev = |stream_kind: &str, seq: i64, ptype: &str, payload: Value| {
        json!({
            "schema_version": 1,
            "payload_schema_version": 1,
            "sequence": seq,
            "causation_id": rid,
            "stream": {"kind": stream_kind, "id": sid},
            "payload_type": ptype,
            "payload": payload,
        })
    };
    let mut muse = MuseEvents::new();
    muse.record(&base_ev(
        "session",
        1,
        "session.run.linked",
        json!({
            "kind": "session_run_linked",
            "run_stream": {"kind": "run", "id": rid},
            "command_id": rid,
        }),
    ))
    .unwrap();
    muse.record(&base_ev(
        "session",
        2,
        "run.lifecycle.started",
        json!({"kind": "run_started"}),
    ))
    .unwrap();
    muse.record(&base_ev(
        "session",
        3,
        "run.output.delta",
        json!({
            "kind": "run_output_delta",
            "text": "working",
            "run_stream": {"kind": "run", "id": rid},
            "command_id": rid,
        }),
    ))
    .unwrap();
    muse.record(&base_ev(
        "exec.usage",
        1,
        "run.usage",
        json!({
            "kind": "run_usage",
            "run_stream": {"kind": "run", "id": rid},
            "command_id": rid,
            "children_included": false,
            "models": [{"model": "m1", "input_tokens": 10, "output_tokens": 4, "cached_tokens": 2}],
        }),
    ))
    .unwrap();
    muse.record(&base_ev(
        "session",
        4,
        "run.terminal.completed",
        json!({
            "kind": "run_terminal",
            "terminal": "completed",
            "text": "final answer",
            "run_stream": {"kind": "run", "id": rid},
            "command_id": rid,
        }),
    ))
    .unwrap();
    assert!(muse.complete);
    assert_eq!(muse.response, "final answer");
}

#[test]
fn usage_composition_and_workspace_provider_helpers_validate() {
    let raw_cfg = json!({
        "worker_id": "worker-1",
        "owner": "forge-owner",
        "database": {
            "host": "/run/postgresql",
            "port": 5432,
            "name": "forge_agent",
            "user": "forge_coding_worker",
        },
        "account": {
            "user": "worker",
            "uid": nix::unistd::geteuid().as_raw(),
            "gid": nix::unistd::getegid().as_raw(),
            "home": "/home/worker",
        },
        "workspace_root": "/srv/forge/workspaces",
        "state_root": "/srv/forge/state",
        "projects": {"homelab": "/srv/repos/homelab"},
        "profiles": {
            "codex-author": {
                "backend": "codex",
                "model": "gpt-5",
                "modes": ["plan", "implement", "review"],
            }
        },
        "binaries": {"codex": "/usr/local/bin/codex"}
    });
    let cfg = parse_config(&raw_cfg).unwrap();
    let _ports = usage_process_ports();
    let _store_cfg = usage_store_config(&cfg);
    assert!(adapter_versions(&cfg).is_ok());

    let uid_str = Uuid::from_u128(0x1).to_string();
    let base_lease = Lease {
        task_id: uid_str.clone(),
        project_alias: "homelab".into(),
        base_revision: "a".repeat(40),
        mode: "implement".into(),
        agent_profile: "codex-author".into(),
        prompt: "p".into(),
        acceptance_criteria: "c".into(),
        recipe: json!({}),
        attempt_id: Uuid::from_u128(0x2).to_string(),
        attempt_token: Uuid::from_u128(0x3).to_string(),
        worker_id: "worker-1".into(),
        incarnation: Uuid::from_u128(0x4).to_string(),
        lease_expires_at: "2099-01-01T00:00:00Z".into(),
        deadline_at: "2099-01-01T00:10:00Z".into(),
        unit_name: "forge-worker.service".into(),
        task_kind: "feature".into(),
        defect: None,
        resume_workspace_digest: None,
        resume_attempt_id: None,
        plan_decision_id: None,
        feedback_id: None,
        feedback_sha256: None,
        repair_source_review_id: None,
        repair_candidate_commit: None,
        scope_plan_decision_id: None,
        parent_task_id: None,
        workflow_id: None,
        workflow_review_id: None,
        review_target_sha256: None,
        workflow_feedback_review_id: None,
        workflow_feedback_sha256: None,
    };
    assert!(!linked_candidate_input(&base_lease));
    let mut linked = base_lease;
    linked.parent_task_id = Some(Uuid::from_u128(0x10).to_string());
    linked.repair_source_review_id = Some(Uuid::from_u128(0x11).to_string());
    linked.feedback_id = Some(Uuid::from_u128(0x12).to_string());
    linked.feedback_sha256 = Some("b".repeat(64));
    linked.repair_candidate_commit = Some("a".repeat(40));
    assert!(linked_candidate_input(&linked));
}
