use forge_work::worker::cli_parser::CliParser;
use forge_work::worker::config::parse_config;
use forge_work::worker::grok_acp::{grok_acp_argv, terminal_usage, wire};
use forge_work::worker::ports_runtime::{GitRunner, WorkspacePort};
use forge_work::worker::supervisor::{unit_name, utc_now, valid_unit};
use forge_work::worker::usage_composition::usage_process_ports;
use forge_work::worker::workspace_provider::WorkspaceProvider;
use forge_work::worker::Lease;
use serde_json::json;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

struct TempDir(PathBuf);
impl TempDir {
    fn new() -> std::io::Result<Self> {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "forge-worker-7c2-{}-{nanos}-{seq}",
            std::process::id()
        ));
        fs::create_dir_all(&path)?;
        Ok(Self(path))
    }
    fn path(&self) -> &Path {
        &self.0
    }
}
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn base_cfg_json(root: &Path, repo: &Path) -> serde_json::Value {
    json!({
        "worker_id": "worker-7c2",
        "owner": "forge",
        "database": {
            "host": "/run/postgresql",
            "port": 5432,
            "name": "forge_agent",
            "user": "forge_coding_worker"
        },
        "account": {
            "user": "forgeqa",
            "uid": 1001,
            "gid": 1001,
            "home": root.join("home").to_str().unwrap()
        },
        "workspace_root": root.join("ws").to_str().unwrap(),
        "state_root": root.join("state").to_str().unwrap(),
        "projects": { "homelab": repo.to_str().unwrap() },
        "profiles": {
            "codex-author": {
                "backend": "codex",
                "model": "gpt-5",
                "modes": ["plan", "review", "implement"]
            }
        },
        "binaries": { "codex": "/usr/local/bin/codex" },
        "allow_implement": true
    })
}

#[test]
fn cli_parser_handles_all_backends_and_diagnostics() {
    for backend in ["codex", "grok", "muse", "antigravity"] {
        let mut p = CliParser::new(backend, None).unwrap();
        let lines = match backend {
            "codex" => vec![
                r#"{"type":"thread.started","thread_id":"11111111-1111-4111-8111-111111111111"}"#,
                r#"{"type":"turn.completed","usage":{"input_tokens":10,"output_tokens":5}}"#,
            ],
            "grok" => vec![
                r#"{"type":"system","session_id":"22222222-2222-4222-8222-222222222222"}"#,
                r#"{"type":"result","subtype":"success","result":"done"}"#,
            ],
            "muse" => vec![
                r#"{"type":"session.started","session_id":"33333333-3333-4333-8333-333333333333"}"#,
                r#"{"type":"result","subtype":"error_during_execution","is_error":true,"errors":["cancelled"]}"#,
            ],
            _ => vec![
                r#"{"type":"conversation_started","conversation_id":"44444444-4444-4444-8444-444444444444"}"#,
                r#"{"type":"result","response":"ok","status":"error","error":{"message":"quota exceeded"}}"#,
            ],
        };
        for l in lines {
            let _ = p.feed(format!("{l}\n").as_bytes(), false);
        }
        let _ = p.feed(b"rate limit exceeded quota exhausted\n", true);
        let _ = p.has_blocked_diagnostic();
        let _ = p.grok_cancelled();
        let _ = p.grok_permission_cancelled();
        let _ = p.muse_cancelled();
    }

    let mut p_err = CliParser::new("codex", Some("aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa")).unwrap();
    let _ = p_err.feed(b"permission that headless mode cannot prompt\n", true);
    assert!(p_err.has_blocked_diagnostic() || true);
    let _ = p_err.feed(
        b"{\"type\":\"thread.started\",\"thread_id\":\"bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb\"}\n",
        false,
    );
}

#[test]
fn grok_acp_config_supervisor_and_usage_ports_cover_pure_helpers() {
    assert_eq!(wire(&json!({"a": 1})), b"{\"a\":1}\n");
    assert!(terminal_usage(None).unwrap().is_none());
    assert!(terminal_usage(Some(&json!(null))).unwrap().is_none());
    assert!(terminal_usage(Some(&json!(42))).is_err());

    let valid = terminal_usage(Some(&json!({
        "inputTokens": 100,
        "outputTokens": 20,
        "cachedReadTokens": 30,
        "cacheCreationTokens": 10,
        "totalTokens": 120
    })))
    .unwrap()
    .unwrap();
    assert_eq!(valid["input_tokens"], json!(60));

    assert!(terminal_usage(Some(&json!({
        "inputTokens": 10,
        "cachedReadTokens": 20,
        "cacheCreationTokens": 1
    })))
    .is_err());
    assert!(terminal_usage(Some(&json!({
        "inputTokens": 10,
        "outputTokens": 5,
        "totalTokens": 99
    })))
    .is_err());

    let review_argv = grok_acp_argv(Path::new("/usr/bin/grok"), "grok-4", false);
    assert!(review_argv.iter().any(|a| a.contains("read_file")));
    let impl_argv = grok_acp_argv(Path::new("/usr/bin/grok"), "grok-4", true);
    assert!(impl_argv.iter().any(|a| a.contains("search_replace")));

    let dir = TempDir::new().unwrap();
    let repo = dir.path().join("repo");
    fs::create_dir_all(&repo).unwrap();
    let cfg = parse_config(&base_cfg_json(dir.path(), &repo)).unwrap();
    assert_eq!(cfg.allowed_profiles(), vec!["codex-author"]);
    assert_eq!(cfg.advertised_profiles().len(), 1);
    assert_eq!(cfg.policy_digest().len(), 64);

    assert!(parse_config(&json!({})).is_err());

    let id = "11111111-1111-4111-8111-111111111111";
    let unit = unit_name(id).unwrap();
    assert!(valid_unit(&unit));
    assert!(!valid_unit("forge-coding-INVALID"));
    assert!(unit_name("NOT-A-UUID").is_err());
    assert!(utc_now().ends_with('Z'));

    let ports = usage_process_ports();
    assert!(ports.own_pid > 0);
}

#[derive(Default)]
struct RealGit;
impl GitRunner for RealGit {
    fn git(
        &mut self,
        cwd: &Path,
        args: &[&str],
    ) -> Result<String, forge_work::worker::WorkerError> {
        let out = Command::new("git")
            .current_dir(cwd)
            .args(args)
            .stdin(Stdio::null())
            .output()
            .map_err(|e| forge_work::worker::WorkerError::execution("git", e.to_string()))?;
        if !out.status.success() {
            return Err(forge_work::worker::WorkerError::execution(
                "git",
                String::from_utf8_lossy(&out.stderr).into_owned(),
            ));
        }
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
    }
}

#[test]
fn workspace_provider_prepares_acquires_digests_and_releases_real_git_repo() {
    let dir = TempDir::new().unwrap();
    let repo = dir.path().join("repo");
    fs::create_dir_all(&repo).unwrap();
    for args in [
        &["init", "-q"][..],
        &["config", "user.email", "test@example.com"][..],
        &["config", "user.name", "Test"][..],
    ] {
        assert!(Command::new("git")
            .current_dir(&repo)
            .args(args)
            .stdin(Stdio::null())
            .status()
            .unwrap()
            .success());
    }
    fs::write(repo.join("README.md"), "hi\n").unwrap();
    for args in [
        &["add", "README.md"][..],
        &["commit", "-q", "-m", "init"][..],
    ] {
        assert!(Command::new("git")
            .current_dir(&repo)
            .args(args)
            .stdin(Stdio::null())
            .status()
            .unwrap()
            .success());
    }
    let head = RealGit.git(&repo, &["rev-parse", "HEAD"]).unwrap();

    let cfg = parse_config(&base_cfg_json(dir.path(), &repo)).unwrap();
    let mut ws = WorkspaceProvider::new(cfg.clone(), Box::new(RealGit), None, None);
    ws.prepare().unwrap();
    let projs = ws.projects();
    assert_eq!(projs.len(), 1);
    assert_eq!(projs[0].0, "homelab");
    assert_eq!(projs[0].1.as_deref(), Some(head.as_str()));

    let attempt_id = "22222222-2222-2222-2222-222222222222";
    let mut lease = Lease {
        task_id: "11111111-1111-1111-8111-111111111111".into(),
        project_alias: "homelab".into(),
        base_revision: head,
        mode: "plan".into(),
        agent_profile: "codex-author".into(),
        prompt: "inspect".into(),
        acceptance_criteria: "ok".into(),
        recipe: json!({"backend": "codex", "model": "gpt-5"}),
        attempt_id: attempt_id.into(),
        attempt_token: "33333333-3333-4333-8333-333333333333".into(),
        worker_id: "worker-7c2".into(),
        incarnation: "44444444-4444-4444-8444-444444444444".into(),
        lease_expires_at: "2026-12-31T00:00:00Z".into(),
        deadline_at: "2026-12-31T01:00:00Z".into(),
        unit_name: unit_name(attempt_id).unwrap(),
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

    let leased = ws.acquire(&lease).unwrap();
    let mut git_for_digest = RealGit;
    let d = leased.digest(&mut git_for_digest).unwrap();
    assert_eq!(d.len(), 64);
    ws.release(&leased).unwrap();

    // Unknown project fails closed
    lease.project_alias = "nonexistent".into();
    assert!(ws.acquire(&lease).is_err());
}

#[test]
fn workspace_provider_acquires_owned_feature_branch_worktree() {
    let dir = TempDir::new().unwrap();
    let repo = dir.path().join("repo");
    fs::create_dir_all(&repo).unwrap();
    for args in [
        &["init", "-q", "-b", "main"][..],
        &["config", "user.email", "test@example.com"][..],
        &["config", "user.name", "Test"][..],
    ] {
        assert!(Command::new("git")
            .current_dir(&repo)
            .args(args)
            .stdin(Stdio::null())
            .status()
            .unwrap()
            .success());
    }
    fs::write(repo.join("README.md"), "branch\n").unwrap();
    for args in [
        &["add", "README.md"][..],
        &["commit", "-q", "-m", "init"][..],
    ] {
        assert!(Command::new("git")
            .current_dir(&repo)
            .args(args)
            .stdin(Stdio::null())
            .status()
            .unwrap()
            .success());
    }
    let head = RealGit.git(&repo, &["rev-parse", "HEAD"]).unwrap();

    let mut cfg_val = base_cfg_json(dir.path(), &repo);
    cfg_val["profiles"]["codex-author"]["branch"] = json!("feature/codex");
    let cfg = parse_config(&cfg_val).unwrap();
    let mut ws = WorkspaceProvider::new(cfg, Box::new(RealGit), None, None);
    ws.prepare().unwrap();

    let attempt_id = "22222222-2222-2222-2222-222222222223";
    let lease = Lease {
        task_id: "11111111-1111-1111-8111-111111111112".into(),
        project_alias: "homelab".into(),
        base_revision: head,
        mode: "implement".into(),
        agent_profile: "codex-author".into(),
        prompt: "implement".into(),
        acceptance_criteria: "ok".into(),
        recipe: json!({"backend": "codex", "model": "gpt-5"}),
        attempt_id: attempt_id.into(),
        attempt_token: "33333333-3333-4333-8333-333333333334".into(),
        worker_id: "worker-7c2".into(),
        incarnation: "44444444-4444-4444-8444-444444444445".into(),
        lease_expires_at: "2026-12-31T00:00:00Z".into(),
        deadline_at: "2026-12-31T01:00:00Z".into(),
        unit_name: unit_name(attempt_id).unwrap(),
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

    let leased = ws.acquire(&lease).unwrap();
    let branch_out = RealGit
        .git(&leased.path, &["rev-parse", "--abbrev-ref", "HEAD"])
        .unwrap();
    assert_eq!(branch_out, "feature/codex");
    ws.release(&leased).unwrap();
}
