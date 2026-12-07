use super::*;

struct TempDir(PathBuf);

impl TempDir {
    fn new(prefix: &str) -> Self {
        let base = std::env::temp_dir()
            .canonicalize()
            .unwrap_or_else(|_| std::env::temp_dir());
        let path = base.join(format!("{prefix}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn shapes() {
    assert!(is_sha("0123456789abcdef0123456789abcdef01234567"));
    assert!(!is_sha("0123456789ABCDEF0123456789abcdef01234567"));
    assert!(is_digest(&"a".repeat(64)));
    assert!(!is_digest(&"a".repeat(63)));
}

#[test]
fn i1a_acquire_with_stale_resume_workspace_digest_returns_needs_reconcile() {
    let root = TempDir::new("forge-i1a-ws");
    let repo = root.0.join("repo");
    let workspaces = root.0.join("workspaces");
    let state = root.0.join("state");
    std::fs::create_dir_all(&repo).unwrap();
    let mut git = crate::worker::ports_runtime::CommandGitRunner::default();
    git.git(&repo, &["init"]).unwrap();
    git.git(&repo, &["config", "user.name", "Forge Test"])
        .unwrap();
    git.git(&repo, &["config", "user.email", "test@example.com"])
        .unwrap();
    std::fs::write(repo.join("README.md"), b"# fixture\n").unwrap();
    git.git(&repo, &["add", "README.md"]).unwrap();
    git.git(&repo, &["commit", "-m", "initial commit"]).unwrap();
    let head = git.git(&repo, &["rev-parse", "HEAD"]).unwrap();
    let head = head.trim().to_string();

    let config = crate::worker::config::parse_config(&serde_json::json!({
        "worker_id": "worker-1",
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
            "home": root.0.join("home").to_string_lossy()
        },
        "workspace_root": workspaces.to_string_lossy(),
        "state_root": state.to_string_lossy(),
        "projects": {
            "homelab": repo.to_string_lossy()
        },
        "profiles": {
            "codex-author": {
                "backend": "codex",
                "model": "gpt-5",
                "modes": ["plan", "implement"],
                "branch": "forge/agent/codex-author"
            }
        },
        "binaries": {
            "codex": "/usr/local/bin/codex"
        },
        "allow_implement": true
    }))
    .unwrap();

    let mut provider = WorkspaceProvider::new(
        config,
        Box::new(crate::worker::ports_runtime::CommandGitRunner::default()),
        None,
        None,
    );
    provider.prepare().unwrap();

    let task_id = "11111111-1111-1111-1111-111111111111";
    let attempt_id = "22222222-2222-2222-2222-222222222222";
    let lease = Lease {
        task_id: task_id.to_string(),
        project_alias: "homelab".to_string(),
        base_revision: head,
        mode: "implement".to_string(),
        agent_profile: "codex-author".to_string(),
        prompt: "revise or resume".to_string(),
        acceptance_criteria: "done".to_string(),
        recipe: serde_json::json!({}),
        attempt_id: attempt_id.to_string(),
        attempt_token: "33333333-3333-3333-3333-333333333333".to_string(),
        worker_id: "worker-1".to_string(),
        incarnation: "44444444-4444-4444-4444-444444444444".to_string(),
        lease_expires_at: "2026-11-29T17:00:00Z".to_string(),
        deadline_at: "2026-11-29T18:00:00Z".to_string(),
        unit_name: crate::worker::supervisor::unit_name(attempt_id).unwrap(),
        task_kind: "feature".to_string(),
        defect: None,
        resume_workspace_digest: Some("f".repeat(64)),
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

    let err = provider.acquire(&lease).unwrap_err();
    assert!(
        matches!(
            err,
            WorkerError::Execution { ref outcome, ref summary }
                if outcome == "needs_reconcile"
                    && summary == "The workspace changed after its reconciliation receipt."
        ),
        "expected needs_reconcile digest mismatch error, got {err:?}"
    );
}
