use super::*;
use crate::worker::config::parse_config;

fn config(state_root: &std::path::Path) -> WorkerConfig {
    let sample = json!({
        "worker_id": "worker-1",
        "owner": "forge",
        "database": {"host": "/run/postgresql", "port": 5432, "name": "forge_agent", "user": "forge_coding_worker"},
        "account": {"user": "forgeqa", "uid": 1001, "gid": 1001, "home": "/home/forgeqa"},
        "workspace_root": "/srv/forge/workspaces",
        "state_root": state_root.to_string_lossy(),
        "projects": {"homelab": "/srv/repos/homelab"},
        "profiles": {
            "codex-author": {"backend": "codex", "model": "gpt-5", "modes": ["plan", "review", "implement"]}
        },
        "binaries": {"codex": "/usr/local/bin/codex"}
    });
    parse_config(&sample).unwrap()
}

fn lease() -> Lease {
    Lease {
        task_id: "11111111-1111-1111-1111-111111111111".to_string(),
        project_alias: "homelab".to_string(),
        base_revision: "a".repeat(40),
        mode: "implement".to_string(),
        agent_profile: "codex-author".to_string(),
        prompt: "do it".to_string(),
        acceptance_criteria: "done".to_string(),
        recipe: json!({"backend": "codex", "model": "gpt-5"}),
        attempt_id: "22222222-2222-2222-2222-222222222222".to_string(),
        attempt_token: "33333333-3333-3333-3333-333333333333".to_string(),
        worker_id: "worker-1".to_string(),
        incarnation: "44444444-4444-4444-4444-444444444444".to_string(),
        lease_expires_at: "2026-11-27T17:00:00Z".to_string(),
        deadline_at: "2026-11-27T18:00:00Z".to_string(),
        unit_name: "forge-task-x".to_string(),
        task_kind: "feature".to_string(),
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
    }
}

fn diagnostic() -> Value {
    json!({
        "version": 1,
        "code": "provider_quota_exhausted",
        "error_sha256": "a".repeat(64),
        "retry_after_seconds": 600,
    })
}

fn has_trusted_ancestors(path: &std::path::Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let euid = geteuid().as_raw();
    path.is_absolute()
        && path.ancestors().all(|dir| {
            let Ok(info) = std::fs::symlink_metadata(dir) else {
                return false;
            };
            let writable = info.mode() & 0o022 != 0;
            let sticky = info.uid() == 0 && info.mode() & 0o1000 != 0;
            info.is_dir() && (info.uid() == 0 || info.uid() == euid) && (!writable || sticky)
        })
}

fn trusted_temp_dir() -> PathBuf {
    let default = std::env::temp_dir();
    let candidate = std::fs::canonicalize(&default).unwrap_or_else(|_| default.clone());
    if has_trusted_ancestors(&candidate) {
        return candidate;
    }
    let var_tmp = PathBuf::from("/var/tmp");
    let var_tmp_canon = std::fs::canonicalize(&var_tmp).unwrap_or(var_tmp);
    if has_trusted_ancestors(&var_tmp_canon) {
        return var_tmp_canon;
    }
    default
}

#[test]
fn record_withholds_then_expires() {
    let root = trusted_temp_dir().join(format!("forge-cooldown-{}", Uuid::new_v4().simple()));
    let now = Arc::new(std::sync::Mutex::new(1_000.0f64));
    let clock: CooldownClock = {
        let now = Arc::clone(&now);
        Arc::new(move || *now.lock().unwrap())
    };
    let mut cooldown = ProviderCooldown::with_clock(config(&root), clock);
    cooldown.prepare().unwrap();
    let (allowed, advertised) = cooldown.selection();
    assert_eq!(allowed, vec!["codex-author".to_string()]);
    assert_eq!(advertised.len(), 1);
    cooldown.record_inner(&lease(), &diagnostic()).unwrap();
    let (allowed, advertised) = cooldown.selection_inner().unwrap();
    assert!(
        allowed.is_empty(),
        "blocked profile is withheld: {allowed:?}"
    );
    assert!(advertised.is_empty());
    // Recording the same attempt again is a no-op.
    cooldown.record(&lease(), &diagnostic());
    *now.lock().unwrap() = 1_601.0;
    let (allowed, _) = cooldown.selection();
    assert_eq!(allowed, vec!["codex-author".to_string()]);
    let _ = std::fs::remove_dir_all(&root);
}
