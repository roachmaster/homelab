//! Batch 7C2 offline tests for `forge_work::worker`: `CommandRunnerProvider::invocation`
//! across plan/defect/review/implement contexts and `Runner` diagnostics/auth cleanup.

use serde_json::json;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use uuid::Uuid;

use crate::worker::config::parse_config;
use crate::worker::contexts::{sha256_hex, PeerReviewContext};
use crate::worker::error::WorkerError;
use crate::worker::lease::Lease;
use crate::worker::ports_runtime::{GitRunner, SupervisorPort};
use crate::worker::runner::{CommandRunnerProvider, InvocationContexts};
use crate::worker::types::{Invocation, StopProof};
use crate::worker::workspace::WorkspaceLease;

struct TempDir(PathBuf);
impl TempDir {
    fn new(tag: &str) -> Self {
        let p = std::env::temp_dir().join(format!("forge-ww7c2-{tag}-{}", Uuid::new_v4()));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).unwrap();
        Self(p)
    }
}
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct StubSup;
impl SupervisorPort for StubSup {
    fn enforces_coding_sandbox(&self) -> bool {
        true
    }
    fn argv(&mut self, _: &Lease, inv: &Invocation) -> Result<Vec<String>, WorkerError> {
        Ok(inv.argv.clone())
    }
    fn proof(&mut self, unit: &str) -> Result<StopProof, WorkerError> {
        Ok(StopProof {
            unit_name: unit.into(),
            scope_stopped: true,
            source: "stub".into(),
            checked_at: "2026-12-01T00:00:00Z".into(),
        })
    }
    fn stop(&mut self, unit: &str) -> Result<StopProof, WorkerError> {
        self.proof(unit)
    }
}

struct StubGit;
impl GitRunner for StubGit {
    fn git(&mut self, _: &Path, _: &[&str]) -> Result<String, WorkerError> {
        Ok("a".repeat(40))
    }
}

#[test]
fn command_runner_invocation_stages_plan_defect_peer_and_auth_cleanup() {
    let tmp = TempDir::new("inv");
    let root = &tmp.0;
    let repo = root.join("repo");
    let ws = root.join("ws");
    let state = root.join("state");
    let home = root.join("home");
    for d in [&repo, &ws, &state, &home] {
        fs::create_dir_all(d).unwrap();
    }
    let bin_codex = root.join("fake-codex");
    let bin_agy = root.join("fake-agy");
    for b in [&bin_codex, &bin_agy] {
        fs::write(b, "#!/bin/sh\nexit 0\n").unwrap();
        fs::set_permissions(b, fs::Permissions::from_mode(0o755)).unwrap();
    }

    let cfg = parse_config(&json!({
        "worker_id": "worker-inv",
        "owner": "forge",
        "database": {"host": "/run/postgresql", "port": 5432, "name": "forge_agent", "user": "forge_coding_worker"},
        "account": {"user": "u", "uid": nix::unistd::geteuid().as_raw(), "gid": nix::unistd::getegid().as_raw(), "home": home.to_str().unwrap()},
        "workspace_root": ws.to_str().unwrap(),
        "state_root": state.to_str().unwrap(),
        "projects": {"homelab": repo.to_str().unwrap()},
        "profiles": {
            "codex-author": {"backend": "codex", "model": "gpt-5", "modes": ["plan", "review", "implement"]},
            "agy-author": {"backend": "antigravity", "model": "gemini-3", "modes": ["plan", "review", "implement"]},
        },
        "binaries": {"codex": bin_codex.to_str().unwrap(), "antigravity": bin_agy.to_str().unwrap()},
        "allow_implement": true,
    }))
    .unwrap();

    let policy_digest = cfg.policy_digest();
    let rp = cfg.resource_profile.clone();

    let mut runner = CommandRunnerProvider::new(
        cfg,
        Box::new(StubSup),
        None,
        None,
        None,
        None,
        Box::new(StubGit),
    )
    .unwrap();
    runner.prepare().unwrap();

    let attempt_id = "22222222-2222-4222-8222-222222222222";
    let base_lease = Lease {
        task_id: "11111111-1111-4111-8111-111111111111".into(),
        project_alias: "homelab".into(),
        base_revision: "a".repeat(40),
        mode: "implement".into(),
        agent_profile: "codex-author".into(),
        prompt: "implement feature".into(),
        acceptance_criteria: "tests pass".into(),
        recipe: json!({
            "version": 2,
            "backend": "codex",
            "model": "gpt-5",
            "mode": "implement",
            "resource_profile": rp,
            "generation_token_limit": null,
            "policy_digest": policy_digest,
        }),
        attempt_id: attempt_id.into(),
        attempt_token: "33333333-3333-4333-8333-333333333333".into(),
        worker_id: "worker-inv".into(),
        incarnation: "44444444-4444-4444-8444-444444444444".into(),
        lease_expires_at: "2026-12-31T00:00:00Z".into(),
        deadline_at: "2026-12-31T01:00:00Z".into(),
        unit_name: crate::worker::supervisor::unit_name(attempt_id).unwrap(),
        task_kind: "defect".into(),
        defect: Some(json!({"summary": "bug", "severity": "major"})),
        resume_workspace_digest: None,
        resume_attempt_id: None,
        plan_decision_id: Some("55555555-5555-4555-8555-555555555555".into()),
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

    let work_dir = ws.join("task-work");
    fs::create_dir_all(&work_dir).unwrap();
    let ws_lease = WorkspaceLease {
        task_id: base_lease.task_id.clone(),
        git_directory: repo.join(".git"),
        repository: repo.clone(),
        path: work_dir,
        base_revision: "a".repeat(40),
        source_repository: None,
        execution_branch: None,
    };

    // 1. Valid plan + defect + progress
    let plan_bytes = b"Step 1: edit\nStep 2: verify\n";
    let mut ctx = InvocationContexts {
        plan: Some(json!({
            "decision_id": "55555555-5555-4555-8555-555555555555",
            "decision": "resume",
            "text": std::str::from_utf8(plan_bytes).unwrap(),
            "note": "approved",
            "plan_attempt_id": "66666666-6666-4666-8666-666666666666",
            "plan_sha256": sha256_hex(plan_bytes),
        })),
        ..Default::default()
    };
    let inv = runner
        .invocation(&base_lease, &ws_lease, false, &ctx)
        .unwrap();
    assert!(!inv.argv.is_empty());
    let scratch_1 = inv.scratch.clone();
    assert!(runner
        .retain_native_auth_cleanup(&scratch_1, &json!({"account": "a"}))
        .is_ok());

    // 2. Tampered plan sha fails closed
    ctx.plan.as_mut().unwrap()["plan_sha256"] = json!("f".repeat(64));
    let mut l2 = base_lease.clone();
    l2.attempt_id = "22222222-2222-4222-8222-222222222223".into();
    assert!(runner.invocation(&l2, &ws_lease, false, &ctx).is_err());

    // 3. Peer review context for antigravity
    let peer_bytes = br#"{"kind":"peer_review"}"#;
    let peer_sha = sha256_hex(peer_bytes);
    let mut l3 = base_lease.clone();
    l3.attempt_id = "22222222-2222-4222-8222-222222222224".into();
    l3.mode = "review".into();
    l3.agent_profile = "agy-author".into();
    l3.task_kind = "feature".into();
    l3.defect = None;
    l3.plan_decision_id = None;
    l3.workflow_id = Some("77777777-7777-4777-8777-777777777777".into());
    l3.workflow_review_id = Some("88888888-8888-4888-8888-888888888888".into());
    l3.review_target_sha256 = Some(peer_sha.clone());
    l3.recipe = json!({
        "version": 2,
        "backend": "antigravity",
        "model": "gemini-3",
        "mode": "review",
        "resource_profile": rp,
        "generation_token_limit": null,
        "policy_digest": policy_digest,
    });
    let ctx_peer = InvocationContexts {
        peer: Some(PeerReviewContext {
            workflow_id: "77777777-7777-4777-8777-777777777777".into(),
            workflow_review_id: "88888888-8888-4888-8888-888888888888".into(),
            target_kind: "plan".into(),
            sha256: peer_sha,
            content: peer_bytes.to_vec(),
        }),
        verdict_retry_note: Some("return raw json".into()),
        ..Default::default()
    };
    let inv3 = runner.invocation(&l3, &ws_lease, false, &ctx_peer).unwrap();
    assert!(!inv3.argv.is_empty());

    // 4. Invalid/mismatched recipe fails verify_recipe
    let mut l_bad = l3;
    l_bad.recipe["model"] = json!("wrong-model");
    assert!(runner
        .invocation(&l_bad, &ws_lease, false, &InvocationContexts::default())
        .is_err());

    // 5. Grok & Muse invocation fail closed on unauthenticated / unsandboxed paths; feedback.build stages context.
    struct NoSandboxSup;
    impl SupervisorPort for NoSandboxSup {
        fn enforces_coding_sandbox(&self) -> bool {
            false
        }
        fn argv(&mut self, _: &Lease, inv: &Invocation) -> Result<Vec<String>, WorkerError> {
            Ok(inv.argv.clone())
        }
        fn proof(&mut self, unit: &str) -> Result<StopProof, WorkerError> {
            Ok(StopProof {
                unit_name: unit.into(),
                scope_stopped: true,
                source: "stub".into(),
                checked_at: "2026-12-01T00:00:00Z".into(),
            })
        }
        fn stop(&mut self, unit: &str) -> Result<StopProof, WorkerError> {
            self.proof(unit)
        }
    }

    let bin_grok = root.join("grok");
    let bin_muse = root.join("muse");
    for b in [&bin_grok, &bin_muse] {
        fs::write(b, "#!/bin/sh\nexit 0\n").unwrap();
        fs::set_permissions(b, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let cfg_gm = parse_config(&json!({
        "worker_id": "worker-gm",
        "owner": "forge",
        "database": {"host": "/run/postgresql", "port": 5432, "name": "forge_agent", "user": "forge_coding_worker"},
        "account": {"user": "u", "uid": nix::unistd::geteuid().as_raw(), "gid": nix::unistd::getegid().as_raw(), "home": home.to_str().unwrap()},
        "workspace_root": ws.to_str().unwrap(),
        "state_root": state.to_str().unwrap(),
        "projects": {"homelab": repo.to_str().unwrap()},
        "profiles": {
            "grok-author": {"backend": "grok", "model": "grok-4", "modes": ["plan", "implement"]},
            "muse-author": {"backend": "muse", "model": "claude-4", "modes": ["plan", "implement"]},
        },
        "binaries": {"grok": bin_grok.to_str().unwrap(), "muse": bin_muse.to_str().unwrap()},
        "allow_implement": true,
    }))
    .unwrap();
    let gm_digest = cfg_gm.policy_digest();
    let gm_rp = cfg_gm.resource_profile.clone();

    let mut runner_nosb = CommandRunnerProvider::new(
        cfg_gm.clone(),
        Box::new(NoSandboxSup),
        None,
        None,
        None,
        None,
        Box::new(StubGit),
    )
    .unwrap();
    for (idx, (prof, backend, model)) in [
        ("grok-author", "grok", "grok-4"),
        ("muse-author", "muse", "claude-4"),
    ]
    .into_iter()
    .enumerate()
    {
        let mut l = base_lease.clone();
        l.attempt_id = format!("22222222-2222-4222-8222-22222222230{idx}");
        l.agent_profile = prof.into();
        l.recipe = json!({
            "version": 2,
            "backend": backend,
            "model": model,
            "mode": "implement",
            "resource_profile": gm_rp,
            "generation_token_limit": null,
            "policy_digest": gm_digest,
        });
        assert!(runner_nosb
            .invocation(&l, &ws_lease, false, &InvocationContexts::default())
            .is_err());
    }

    let mut runner_sb = CommandRunnerProvider::new(
        cfg_gm,
        Box::new(StubSup),
        None,
        None,
        None,
        None,
        Box::new(StubGit),
    )
    .unwrap();
    for (idx, (prof, backend, model)) in [
        ("grok-author", "grok", "grok-4"),
        ("muse-author", "muse", "claude-4"),
    ]
    .into_iter()
    .enumerate()
    {
        let mut l = base_lease.clone();
        l.attempt_id = format!("22222222-2222-4222-8222-22222222240{idx}");
        l.agent_profile = prof.into();
        l.recipe = json!({
            "version": 2,
            "backend": backend,
            "model": model,
            "mode": "implement",
            "resource_profile": gm_rp,
            "generation_token_limit": null,
            "policy_digest": gm_digest,
        });
        // No auth file in home -> cleanly fails in stage_native.
        assert!(runner_sb
            .invocation(&l, &ws_lease, false, &InvocationContexts::default())
            .is_err());
    }
}
