//! Offline coverage tests for `cli_parser`, `workspace_provider`, and `worker::engine` helpers.

use std::path::Path;

use crate::worker::cli_parser::{classify_provider_error, CliParser};
use crate::worker::config::parse_config;
use crate::worker::error::WorkerError;
use crate::worker::lease::Lease;
use crate::worker::ports_runtime::{GitRunner, WorkspacePort};
use crate::worker::types::RecoveryLease;
use crate::worker::workspace_provider::WorkspaceProvider;
use serde_json::json;
use uuid::Uuid;

struct DummyGit;
impl GitRunner for DummyGit {
    fn git(&mut self, _repo: &Path, args: &[&str]) -> Result<String, WorkerError> {
        if args.first() == Some(&"rev-parse") {
            return Ok(format!("{}\n", "a".repeat(40)));
        }
        Ok(String::new())
    }
}

#[test]
fn cli_parser_covers_all_backends_and_diagnostic_classifications() {
    assert!(CliParser::new("invalid", None).is_err());

    let proof = |stopped: bool| crate::worker::types::StopProof {
        unit_name: "unit-1".into(),
        scope_stopped: stopped,
        source: "test".into(),
        checked_at: "2026-12-05T00:00:00Z".into(),
    };

    let uuid = Uuid::new_v4().to_string();
    let mut agy = CliParser::new("antigravity", Some(&uuid)).unwrap();
    agy.feed(
        format!("{{\"event\":\"init\",\"conversation_id\":\"{uuid}\"}}\n").as_bytes(),
        false,
    )
    .unwrap();
    agy.feed(
        format!(
            "{{\"event\":\"result\",\"result\":{{\"conversation_id\":\"{uuid}\",\"status\":\"SUCCESS\",\"response\":\"Done.\"}}}}\n"
        )
        .as_bytes(),
        false,
    )
    .unwrap();
    let out = agy.finish(0, proof(true), false).unwrap();
    assert_eq!(out.status, "awaiting_review");

    // Unstopped scope transitions to needs_reconcile
    assert_eq!(
        agy.finish(0, proof(false), false).unwrap().status,
        "needs_reconcile"
    );

    // Bad conversation switch rejects cleanly
    let other = Uuid::new_v4().to_string();
    assert!(agy
        .feed(
            format!("{{\"event\":\"init\",\"conversation_id\":\"{other}\"}}\n").as_bytes(),
            false
        )
        .is_err());

    // Codex + stderr quota blocked classification
    let mut codex = CliParser::new("codex", None).unwrap();
    codex
        .feed(b"quota_exhausted: account quota reached\n", true)
        .unwrap();
    let blocked = codex.finish(1, proof(true), false).unwrap();
    assert_eq!(blocked.status, "quota_blocked");

    // Grok + Muse interrupted outcomes
    let mut grok = CliParser::new("grok", None).unwrap();
    assert_eq!(
        grok.finish(0, proof(true), true).unwrap().status,
        "cancelled"
    );
    let mut muse = CliParser::new("muse", None).unwrap();
    assert_eq!(muse.finish(1, proof(true), false).unwrap().status, "failed");

    let _ = classify_provider_error("429 rate limit exceeded");
    let _ = classify_provider_error("permission denied");
}

#[test]
fn workspace_provider_prepare_projects_and_inspect_work_offline() {
    let root = std::env::temp_dir().join(format!("fww-wp-{}", Uuid::new_v4()));
    let _ = std::fs::remove_dir_all(&root);
    let repo = root.join("repo");
    std::fs::create_dir_all(&repo).unwrap();

    let cfg = parse_config(&json!({
        "worker_id": "worker-1",
        "owner": "owner-1",
        "database": {"host": "/run/postgresql", "port": 5432, "name": "forge_agent", "user": "forge_coding_worker"},
        "account": {"user": "forgeqa", "uid": nix::unistd::geteuid().as_raw(), "gid": nix::unistd::getgid().as_raw(), "home": root.join("home")},
        "workspace_root": root.join("workspaces"),
        "state_root": root.join("state"),
        "projects": {"homelab": repo},
        "profiles": {"codex": {"backend": "codex", "model": "fixture", "modes": ["plan", "implement", "review"]}},
        "binaries": {"codex": "/usr/bin/false"},
    }))
    .unwrap();

    let mut wp = WorkspaceProvider::new(cfg, Box::new(DummyGit), None, None);
    wp.prepare().unwrap();
    let projects = wp.projects();
    assert_eq!(projects.len(), 1);
    assert_eq!(projects[0].1.as_deref(), Some("a".repeat(40).as_str()));

    let rec = RecoveryLease {
        owner_id: "owner-1".into(),
        task_id: Uuid::new_v4().to_string(),
        project_alias: "homelab".into(),
        base_revision: "a".repeat(40),
        attempt_id: Uuid::new_v4().to_string(),
        worker_id: "worker-1".into(),
        incarnation: Uuid::new_v4().to_string(),
        unit_name: "unit-1".into(),
    };
    let _ = wp.inspect(&rec);
    let bad_lease = Lease {
        task_id: Uuid::new_v4().to_string(),
        project_alias: "unknown".into(),
        base_revision: "a".repeat(40),
        mode: "plan".into(),
        agent_profile: "codex".into(),
        prompt: "p".into(),
        acceptance_criteria: "c".into(),
        recipe: json!({"backend": "codex"}),
        attempt_id: Uuid::new_v4().to_string(),
        attempt_token: "t".into(),
        worker_id: "worker-1".into(),
        incarnation: Uuid::new_v4().to_string(),
        lease_expires_at: "2030-01-01T00:00:00Z".into(),
        deadline_at: "2030-01-01T01:00:00Z".into(),
        unit_name: "unit-1".into(),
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
    assert!(wp.acquire(&bad_lease).is_err());

    let _ = std::fs::remove_dir_all(&root);
}
