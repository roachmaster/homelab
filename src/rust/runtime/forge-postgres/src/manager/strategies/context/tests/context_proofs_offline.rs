//! Offline tests for ExternalContextProvider, PeerContextProvider, ReviewContextProvider,
//! BuildContextProvider, PeerCandidateSource, ReviewCandidateSource, and model_route_proofs helpers.

use crate::boot::memory::{ScriptedReply, ScriptedSessionProvider};
use crate::boot::DatabaseSessionFactory;
use crate::config::PgConfig;
use crate::dao::DatabaseSession;
use crate::manager::strategies::context::candidate_source::{
    read_regular, PeerCandidateSource, ReviewCandidateSource,
};
use crate::manager::strategies::context::context_providers::{
    BuildContextProvider, PeerContextProvider, ReviewContextProvider,
};
use crate::manager::strategies::context::external_context::{
    ExternalArtifactPort, ExternalContextProvider, ExternalGitPort,
};
use crate::manager::strategies::context::model_route_proofs::{PinnedBinaryProof, QuotaAuditProof};
use crate::worker::WorkerApi;
use forge_core::provider::Factory;
use forge_work::canonical::{canonical_json, loose_json, sha256_hex};
use forge_work::execution_policy::{BinaryPinRecovery, ModelRoute};
use forge_work::model_route::{BinaryProofPort, QuotaProofPort};
use forge_work::pinned_recipe::PinnedRecipe;
use forge_work::worker::error::WorkerError;
use forge_work::worker::lease::Lease;
use forge_work::worker::ports_runtime::GitRunner;
use forge_work::worker::ports_worker::{ExternalContextPort, PeerContextPort, ReviewContextPort};
use forge_work::worker::workspace::WorkspaceLease;
use forge_work::workflow_policy::{CatalogProfile, WorkflowCatalog};
use forge_work::WorkError;
use serde_json::{json, Value};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use uuid::Uuid;

fn sha64(c: char) -> String {
    std::iter::repeat(c).take(64).collect()
}

fn sha40(c: char) -> String {
    std::iter::repeat(c).take(40).collect()
}

fn api(sessions: &ScriptedSessionProvider) -> WorkerApi {
    let f =
        DatabaseSessionFactory::with_provider(PgConfig::new("codex"), Arc::new(sessions.clone()));
    WorkerApi::new(f.create().unwrap())
}

fn create_dir_all_mode(path: &Path, mode: u32) {
    let mut missing = Vec::new();
    let mut current = path;
    while !current.exists() {
        missing.push(current.to_path_buf());
        match current.parent() {
            Some(parent) => current = parent,
            None => break,
        }
    }
    std::fs::create_dir_all(path).unwrap();
    for dir in missing.into_iter().rev() {
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(mode)).unwrap();
    }
}

struct TempDir(PathBuf);
impl TempDir {
    fn new(prefix: &str) -> Self {
        let p = std::env::temp_dir().join(format!("{prefix}-{}", Uuid::new_v4()));
        create_dir_all_mode(&p, 0o700);
        Self(p)
    }
}
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct FakeGit {
    head: String,
    tree: String,
    diff: Vec<u8>,
}
impl GitRunner for FakeGit {
    fn git(&mut self, _repo: &Path, args: &[&str]) -> Result<String, WorkerError> {
        if args.starts_with(&["rev-parse"]) {
            return Ok(self.head.clone());
        }
        Ok(String::new())
    }
}
impl ExternalGitPort for FakeGit {
    fn git_bytes(&mut self, _repo: &Path, args: &[&str]) -> Result<Vec<u8>, WorkerError> {
        if args.starts_with(&["rev-parse"]) {
            return Ok(self.tree.as_bytes().to_vec());
        }
        Ok(self.diff.clone())
    }
}

struct FakeArtifact(String, String);
impl ExternalArtifactPort for FakeArtifact {
    fn acquire(&mut self, _path: &Path, commit: &str) -> Result<String, WorkerError> {
        if commit == sha40('c') {
            Ok(self.0.clone())
        } else {
            Ok(self.1.clone())
        }
    }
}

fn base_lease(uid: Uuid, aid: Uuid, dir: &Path) -> (Lease, WorkspaceLease) {
    let unit = forge_work::worker::supervisor::unit_name(&aid.to_string()).unwrap();
    let lease = Lease {
        task_id: uid.to_string(),
        project_alias: "homelab".into(),
        base_revision: sha40('a'),
        mode: "review".into(),
        agent_profile: "grok".into(),
        prompt: "p".into(),
        acceptance_criteria: "ac".into(),
        recipe: json!({}),
        attempt_id: aid.to_string(),
        attempt_token: aid.to_string(),
        worker_id: "w1".into(),
        incarnation: uid.to_string(),
        lease_expires_at: "2026-12-05T13:00:00Z".into(),
        deadline_at: "2026-12-05T14:00:00Z".into(),
        unit_name: unit,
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
        workflow_id: Some(uid.to_string()),
        workflow_review_id: None,
        review_target_sha256: None,
        workflow_feedback_review_id: None,
        workflow_feedback_sha256: None,
    };
    let repo = dir.join("repo");
    let git_dir = repo.join(".git");
    create_dir_all_mode(&git_dir, 0o755);
    let ws = WorkspaceLease {
        path: dir.to_path_buf(),
        repository: repo,
        git_directory: git_dir,
        task_id: uid.to_string(),
        base_revision: sha40('a'),
        source_repository: None,
        execution_branch: None,
    };
    (lease, ws)
}

#[test]
fn external_context_provider_works_offline() {
    let tmp = TempDir::new("forge-ext-ctx");
    let uid = Uuid::new_v4();
    let aid = Uuid::new_v4();
    let (lease, ws) = base_lease(uid, aid, &tmp.0);

    let source_text = "Plan text line 1";
    let plan_target = json!({
        "version": 1,
        "kind": "external_database_review",
        "workflow_id": uid.to_string(),
        "review_id": uid.to_string(),
        "reviewer_task_id": uid.to_string(),
        "reviewer_profile": "grok",
        "target_kind": "plan",
        "source_task_id": uid.to_string(),
        "source_assignment_id": uid.to_string(),
        "source_sha256": sha256_hex(source_text.as_bytes()),
        "source_revision": 1,
        "source_base_revision": sha40('a'),
        "review_base_revision": sha40('a'),
        "request_prompt": "req",
        "acceptance_criteria": "ac",
        "source_content": source_text,
        "approved_plan": Value::Null,
        "candidate": Value::Null,
        "required_attestations": [],
    });
    let target_json = canonical_json(&plan_target);
    let target_sha = sha256_hex(target_json.as_bytes());

    let sessions = ScriptedSessionProvider::new();
    sessions.on_sql(
        "forge_external_workflow_worker_api.read_context",
        ScriptedReply::json_col(json!({
            "target_json": target_json,
            "target_sha256": target_sha,
        })),
    );

    let mut provider = ExternalContextProvider::new(
        api(&sessions),
        Box::new(FakeGit {
            head: sha40('c'),
            tree: sha40('e'),
            diff: b"diff".to_vec(),
        }),
        Some(Box::new(FakeArtifact("art-1".into(), "art-0".into()))),
    );
    let ctx = provider.acquire(&lease, &ws).unwrap().unwrap();
    assert_eq!(ctx.target_kind, "plan");
    assert_eq!(ctx.sha256, target_sha);

    // None envelope
    sessions.on_sql(
        "forge_external_workflow_worker_api.read_context",
        ScriptedReply::empty_row(),
    );
    assert!(provider.acquire(&lease, &ws).unwrap().is_none());
}

#[test]
fn peer_and_candidate_sources_and_review_contexts_work_offline() {
    let tmp = TempDir::new("forge-peer-ctx");
    let ws_root = tmp.0.join("ws");
    create_dir_all_mode(&ws_root, 0o700);
    let uid = Uuid::new_v4();
    let aid = Uuid::new_v4();
    let wf_rev_id = Uuid::new_v4();
    let rev_id = Uuid::new_v4();
    let (mut lease, ws) = base_lease(uid, aid, &ws_root);

    let ws_digest = ws
        .source_digest(&mut FakeGit {
            head: sha40('a'),
            tree: sha40('t'),
            diff: vec![],
        })
        .unwrap();

    // Prepare PeerCandidateSource files
    let pub_dir = tmp.0.join("publication").join(rev_id.to_string());
    let src_repo = pub_dir.join("repository");
    create_dir_all_mode(&src_repo.join(".git"), 0o700);
    let rev_manifest = json!({
        "review_id": rev_id.to_string(),
        "task_id": uid.to_string(),
        "attempt_id": aid.to_string(),
        "candidate_commit": sha40('c'),
        "candidate_workspace_digest": ws_digest,
        "gate_manifest_sha256": sha64('a'),
        "integration_base": sha40('a'),
        "checks_passed": true,
    });
    let rev_json_path = pub_dir.join("review.json");
    std::fs::write(&rev_json_path, serde_json::to_vec(&rev_manifest).unwrap()).unwrap();
    std::fs::set_permissions(&rev_json_path, std::fs::Permissions::from_mode(0o600)).unwrap();

    // PeerReviewTarget JSON ("plan" target)
    let src_uid = Uuid::new_v4();
    let plan_body = "Plan markdown body";
    let plan_target = json!({
        "version": 1,
        "workflow_id": uid.to_string(),
        "workflow_review_id": wf_rev_id.to_string(),
        "policy_digest": sha64('b'),
        "target_kind": "plan",
        "reviewer_task_id": uid.to_string(),
        "author_profile": "codex",
        "reviewer_profile": "grok",
        "source_task_id": src_uid.to_string(),
        "source_attempt_id": aid.to_string(),
        "source_result_sha256": sha256_hex(plan_body.as_bytes()),
        "source_revision": 1,
        "base_revision": sha40('a'),
        "plan_revision": 0,
        "plan_decision_id": Value::Null,
        "review_id": Value::Null,
        "candidate_commit": Value::Null,
        "gate_manifest_sha256": Value::Null,
        "workspace_digest": Value::Null,
        "integration_base": Value::Null,
        "source_text": plan_body,
        "request_prompt": "req",
        "acceptance_criteria": "ac",
        "findings": [],
        "verification": Value::Null,
        "approved_plan": Value::Null,
    });
    let target_json = canonical_json(&plan_target);
    let target_sha = sha256_hex(target_json.as_bytes());
    lease.workflow_review_id = Some(wf_rev_id.to_string());
    lease.review_target_sha256 = Some(target_sha.clone());

    let sessions = ScriptedSessionProvider::new();
    sessions.on_sql(
        "forge_coding_worker_api.read_review_target",
        ScriptedReply::json_col(json!({
            "target_json": target_json,
            "target_sha256": target_sha,
        })),
    );

    let pcs = PeerCandidateSource {
        state_root: tmp.0.clone(),
        projects: vec![("homelab".into(), ws.repository.clone())],
        git: Box::new(FakeGit {
            head: sha40('c'),
            tree: sha40('t'),
            diff: vec![],
        }),
    };
    let mut peer = PeerContextProvider::new(
        api(&sessions),
        Some(pcs),
        Box::new(FakeGit {
            head: sha40('a'),
            tree: sha40('t'),
            diff: vec![],
        }),
    );
    peer.prepare_source(&lease).unwrap();
    let prc = PeerContextPort::acquire(&mut peer, &lease, &ws).unwrap();
    assert_eq!(prc.target_kind, "plan");

    // ReviewCandidateSource::ensure
    let mut rcs = ReviewCandidateSource {
        state_root: tmp.0.clone(),
        git: Box::new(FakeGit {
            head: sha40('c'),
            tree: sha40('t'),
            diff: vec![],
        }),
    };
    let mut rep_lease = lease.clone();
    rep_lease.parent_task_id = Some(uid.to_string());
    rep_lease.feedback_id = Some(uid.to_string());
    rep_lease.repair_source_review_id = Some(rev_id.to_string());
    rep_lease.repair_candidate_commit = Some(sha40('c'));
    rep_lease.base_revision = sha40('c');
    rcs.ensure(&rep_lease, &ws.repository).unwrap();

    // ReviewContextProvider (legacy resume note path + repair feedback + BuildContextProvider)
    let mut rlease = lease.clone();
    rlease.workflow_review_id = None;
    rlease.review_target_sha256 = None;
    rlease.resume_attempt_id = Some(aid.to_string());
    sessions.on_sql(
        "forge_coding_worker_api.read_feedback",
        ScriptedReply::json_col(json!({
            "feedback": Value::Null,
            "feedback_json": Value::Null,
            "legacy_resume_note": "continue cleanly",
        })),
    );
    let mut rcp = ReviewContextProvider::new(
        api(&sessions),
        Some(BuildContextProvider::new(
            api(&sessions),
            &tmp.0,
            &tmp.0.join("results"),
        )),
        Box::new(FakeGit {
            head: sha40('a'),
            tree: sha40('t'),
            diff: vec![],
        }),
    );
    let rctx = ReviewContextPort::acquire(&mut rcp, &rlease, &ws)
        .unwrap()
        .unwrap();
    assert_eq!(rctx.legacy_resume_note, "continue cleanly");

    // Structured repair feedback validation + BuildContextProvider error on missing native delivery context
    let fb_doc = json!({
        "version": 1,
        "feedback_id": uid.to_string(),
        "task_id": uid.to_string(),
        "parent_attempt_id": aid.to_string(),
        "plan_decision_id": Value::Null,
        "source_revision": 1,
        "parent_result_sha256": sha64('e'),
        "reconciliation_receipt_id": uid.to_string(),
        "workspace_digest": ws_digest,
        "candidate_commit": sha40('a'),
        "integration_base": sha40('a'),
        "gate_manifest_sha256": sha64('f'),
        "round": 1,
        "disposition": "repair",
        "agent_profile": "codex",
        "summary": "fix bug",
        "findings": [{"finding_id": "f1", "category": "source", "summary": "bad"}],
    });
    let fb_str = loose_json(&fb_doc);
    forge_work::feedback::validate_feedback(&fb_doc).unwrap();
    let fb_sha = sha256_hex(fb_str.as_bytes());
    rlease.mode = "implement".into();
    rlease.agent_profile = "codex".into();
    rlease.feedback_id = Some(uid.to_string());
    rlease.feedback_sha256 = Some(fb_sha);
    rlease.resume_attempt_id = Some(aid.to_string());
    rlease.resume_workspace_digest = Some(ws_digest.clone());
    rlease.repair_candidate_commit = Some(sha40('a'));
    rlease.repair_source_review_id = Some(rev_id.to_string());
    rlease.parent_task_id = Some(uid.to_string());
    sessions.on_sql(
        "forge_coding_worker_api.read_feedback",
        ScriptedReply::json_col(json!({
            "feedback": fb_doc,
            "feedback_json": fb_str,
            "legacy_resume_note": "",
        })),
    );
    sessions.on_sql(
        "forge_coding_worker_api.read_native_delivery_context",
        ScriptedReply::empty_row(),
    );
    let rctx2 = ReviewContextPort::acquire(&mut rcp, &rlease, &ws)
        .unwrap()
        .unwrap();
    assert_eq!(rctx2.finding_ids, vec!["f1".to_string()]);
    assert_eq!(
        read_regular(&rev_json_path, unsafe_euid(), 65536)
            .unwrap()
            .len()
            > 0,
        true
    );
}

fn unsafe_euid() -> u32 {
    nix::unistd::geteuid().into()
}

struct DummyCatalog;
impl WorkflowCatalog for DummyCatalog {
    fn profile(&self, _alias: &str) -> Option<CatalogProfile> {
        None
    }
    fn resolve(
        &self,
        _profile: &str,
        _mode: &str,
        _matcher: &dyn for<'a, 'b, 'c> Fn(
            Option<&'a str>,
            Option<&'b str>,
            Option<&'c str>,
        ) -> bool,
    ) -> Option<PinnedRecipe> {
        None
    }
    fn resolve_backup(
        &self,
        _profile: &str,
        _model: &str,
        _mode: &str,
        _matcher: &dyn for<'a, 'b, 'c> Fn(
            Option<&'a str>,
            Option<&'b str>,
            Option<&'c str>,
        ) -> bool,
    ) -> Option<PinnedRecipe> {
        None
    }
}

#[test]
fn model_route_proofs_reject_non_root_fixtures_cleanly_offline() {
    let tmp = TempDir::new("forge-route-proofs");
    let manifest = tmp.0.join("quota.json");
    let cfg = tmp.0.join("cfg.toml");
    let bin_manifest = tmp.0.join("bin.json");
    std::fs::write(&manifest, b"{}").unwrap();
    std::fs::write(&cfg, b"owner = 'codex'").unwrap();
    std::fs::write(&bin_manifest, b"{}").unwrap();
    for p in [&manifest, &cfg, &bin_manifest] {
        std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o600)).unwrap();
    }

    let quota = QuotaAuditProof::new(manifest, cfg, tmp.0.clone(), unsafe_euid());
    let uid = Uuid::new_v4();
    let route = ModelRoute {
        project_alias: "homelab".into(),
        task_id: uid,
        attempt_id: uid,
        expected_revision: 1,
        reconciliation_receipt_id: uid,
        model: "gpt".into(),
        idempotency_key: "k1".into(),
        note: "quota".into(),
    };
    let err = quota
        .acquire(
            &route,
            &json!({"owner_id": "codex"}),
            &json!({}),
            &json!({}),
            &DummyCatalog,
        )
        .unwrap_err();
    assert!(matches!(err, WorkError::Store { .. }));

    let bin = PinnedBinaryProof::new(bin_manifest);
    let rec = BinaryPinRecovery {
        project_alias: "homelab".into(),
        task_id: uid,
        attempt_id: uid,
        expected_revision: 1,
        reconciliation_receipt_id: uid,
        idempotency_key: "k2".into(),
        note: "pin".into(),
    };
    assert!(bin
        .acquire(&rec, &json!({"owner_id": "codex"}), &json!({}), &json!({}))
        .is_err());
    let _ = DatabaseSession::new;
}

#[test]
fn quota_audit_pinned_binary_and_build_context_succeed_offline() {
    let tmp = TempDir::new("forge-proofs-ok");
    let euid = unsafe_euid();
    let uid = Uuid::new_v4();
    let aid = Uuid::new_v4();
    let wid = Uuid::new_v4();
    let rid = Uuid::new_v4();
    let rev_id = Uuid::new_v4();
    let fb_id = Uuid::new_v4();
    let action_id = Uuid::new_v4();
    let recipe_digest = sha64('a');

    // 1. QuotaAuditProof full happy path
    let cfg_path = tmp.0.join("selected-worker.json");
    let logical_bin_path = "/opt/forge/1.0.0/agy";
    let bin_path = tmp.0.join("opt/forge/1.0.0/agy");
    create_dir_all_mode(bin_path.parent().unwrap(), 0o755);
    std::fs::write(&bin_path, b"#!/bin/sh\necho ok\n").unwrap();
    std::fs::set_permissions(&bin_path, std::fs::Permissions::from_mode(0o700)).unwrap();
    let bin_sha = sha256_hex(b"#!/bin/sh\necho ok\n");

    let worker_cfg_doc = json!({
        "worker_id": "w1",
        "owner": "codex",
        "database": {"host": "/var/run/postgresql", "port": 5432, "name": "forge_agent", "user": "forge_coding_worker"},
        "account": {"user": "codex", "uid": i64::from(euid.max(1)), "gid": 1000, "home": tmp.0},
        "workspace_root": tmp.0.join("ws-root"),
        "state_root": tmp.0.join("state-root"),
        "projects": {"homelab": tmp.0.join("repo-root")},
        "profiles": {
            "agy-primary": {"backend": "antigravity", "model": "gemini-3", "modes": ["plan"], "execution_enabled": true}
        },
        "binaries": {"antigravity": logical_bin_path}
    });
    let cfg_bytes = serde_json::to_vec(&worker_cfg_doc).unwrap();
    std::fs::write(&cfg_path, &cfg_bytes).unwrap();
    std::fs::set_permissions(&cfg_path, std::fs::Permissions::from_mode(0o600)).unwrap();

    let log_name = "cli-20261205_120000.log";
    let log_bytes = b"E1205 12:00:00.000000 4242 worker] insufficient_quota for model\n";
    let log_path = tmp.0.join(log_name);
    std::fs::write(&log_path, log_bytes).unwrap();
    std::fs::set_permissions(&log_path, std::fs::Permissions::from_mode(0o600)).unwrap();

    let quota_manifest = tmp.0.join("quota-ok.json");
    let quota_doc = json!({
        "version": 1,
        "owner": "codex",
        "model": "gpt-5",
        "source_config_sha256": sha256_hex(&cfg_bytes),
        "observations": [{
            "workflow_id": wid.to_string(),
            "task_id": uid.to_string(),
            "attempt_id": aid.to_string(),
            "source_revision": 1,
            "recipe_digest": recipe_digest,
            "log_file": log_name,
            "log_sha256": sha256_hex(log_bytes),
        }]
    });
    std::fs::write(&quota_manifest, serde_json::to_vec(&quota_doc).unwrap()).unwrap();
    std::fs::set_permissions(&quota_manifest, std::fs::Permissions::from_mode(0o600)).unwrap();

    let quota = QuotaAuditProof::new(quota_manifest, cfg_path.clone(), tmp.0.clone(), euid)
        .with_expected_root_uid(euid);
    let route = ModelRoute {
        project_alias: "homelab".into(),
        task_id: uid,
        attempt_id: aid,
        expected_revision: 1,
        reconciliation_receipt_id: rid,
        model: "gpt-5".into(),
        idempotency_key: "k-quota".into(),
        note: "quota".into(),
    };
    let attempt = json!({
        "recipe_digest": recipe_digest,
        "started_at": "2026-12-05T11:59:00Z",
        "finished_at": "2026-12-05T12:01:00Z",
    });
    let ev = quota
        .acquire(
            &route,
            &json!({"owner_id": "codex"}),
            &attempt,
            &json!({"workflow_id": wid.to_string()}),
            &DummyCatalog,
        )
        .unwrap();
    assert_eq!(ev.model, "gpt-5");

    // 2. PinnedBinaryProof full happy path
    let bin_manifest = tmp.0.join("pin-ok.json");
    let pin_doc = json!({
        "version": 1,
        "owner": "codex",
        "binary": {"path": logical_bin_path, "sha256": bin_sha, "version": "1.0.0"},
        "worker": {
            "config_path": cfg_path,
            "config_sha256": sha256_hex(&cfg_bytes),
            "worker_id": "w1",
            "uid": i64::from(euid.max(1)),
            "incarnation": Uuid::new_v4().to_string(),
            "activated_at": "2026-12-05T12:00:00Z",
        },
        "sources": [{
            "workflow_id": wid.to_string(),
            "task_id": uid.to_string(),
            "attempt_id": aid.to_string(),
            "source_revision": 1,
            "recipe_digest": recipe_digest,
            "reconciliation_receipt_id": rid.to_string(),
        }]
    });
    std::fs::write(&bin_manifest, serde_json::to_vec(&pin_doc).unwrap()).unwrap();
    std::fs::set_permissions(&bin_manifest, std::fs::Permissions::from_mode(0o600)).unwrap();

    let bin_proof = PinnedBinaryProof::new(bin_manifest)
        .with_expected_root_uid(euid)
        .with_binary_root_override(tmp.0.clone());
    let rec = BinaryPinRecovery {
        project_alias: "homelab".into(),
        task_id: uid,
        attempt_id: aid,
        expected_revision: 1,
        reconciliation_receipt_id: rid,
        idempotency_key: "k-pin".into(),
        note: "pin".into(),
    };
    let parsed_wcfg = forge_work::worker::config::parse_config(&worker_cfg_doc).unwrap();
    let task_doc = json!({
        "owner_id": "codex",
        "recipe_digest": recipe_digest,
        "agent_profile": "agy-primary",
        "pinned_recipe": {
            "version": 2,
            "backend": "antigravity",
            "model": "gemini-3",
            "resource_profile": parsed_wcfg.resource_profile,
            "mode": "plan",
            "generation_token_limit": null,
            "policy_digest": parsed_wcfg.policy_digest(),
        },
    });
    if euid > 0 {
        let bin_ev = bin_proof
            .acquire(
                &rec,
                &task_doc,
                &json!({}),
                &json!({"workflow_id": wid.to_string()}),
            )
            .unwrap();
        assert_eq!(bin_ev.worker_id, "w1");
    }

    // 3. BuildContextProvider full happy path + worker_contexts factories
    let state_root = tmp.0.join("state");
    let results_root = tmp.0.join("results");
    let review_dir = state_root.join("publication").join(rev_id.to_string());
    let action_dir = state_root
        .join("publication/native-ci/actions")
        .join(action_id.to_string());
    create_dir_all_mode(&review_dir, 0o700);
    create_dir_all_mode(&action_dir, 0o700);
    create_dir_all_mode(&results_root, 0o700);

    let tested = sha40('c');
    let main_rev = sha40('e');
    let gate_sha = sha64('b');
    let tree_sha = sha40('d');
    let build_ref = json!({
        "provider": "jenkins",
        "job": "forge-native-candidate",
        "action_id": action_id.to_string(),
        "queue_id": 11,
        "build_number": 7,
    });
    let delivery_failure = json!({
        "version": 1,
        "tested_candidate": tested,
        "current_main": main_rev,
        "build": build_ref,
        "conflict_paths": ["src/lib.rs"],
    });
    let fb_doc = json!({
        "parent_attempt_id": aid.to_string(),
        "candidate_commit": tested,
        "gate_manifest_sha256": gate_sha,
    });
    let fb_bytes = serde_json::to_vec(&fb_doc).unwrap();
    let fb_sha = sha256_hex(&fb_bytes);
    let rev_manifest = json!({
        "review_id": rev_id.to_string(),
        "task_id": uid.to_string(),
        "attempt_id": aid.to_string(),
        "candidate_commit": tested,
        "gate_manifest_sha256": gate_sha,
        "delivery_failure": delivery_failure,
    });
    let write_priv = |p: &Path, data: &[u8]| {
        std::fs::write(p, data).unwrap();
        std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o600)).unwrap();
    };
    write_priv(
        &review_dir.join("review.json"),
        &serde_json::to_vec(&rev_manifest).unwrap(),
    );

    let binding_doc = json!({
        "scope": {
            "task_id": uid.to_string(),
            "attempt_id": aid.to_string(),
            "project_alias": "homelab",
        },
        "request": {
            "action_id": action_id.to_string(),
            "workflow_id": wid.to_string(),
            "candidate_commit": tested,
            "candidate_tree": tree_sha,
            "gate_manifest_sha256": gate_sha,
            "correlation_id": "corr-1",
            "integration_base": main_rev,
        }
    });
    write_priv(
        &action_dir.join("native-binding.json"),
        &serde_json::to_vec(&binding_doc).unwrap(),
    );

    let build_log = b"cargo test failed: exit 1\n";
    let result_doc = json!({
        "action_id": action_id.to_string(),
        "workflow_id": wid.to_string(),
        "candidate_commit": tested,
        "candidate_tree": tree_sha,
        "gate_manifest_sha256": gate_sha,
        "correlation_id": "corr-1",
        "expected_main": main_rev,
        "status": "FAILURE",
        "log_sha256": sha256_hex(build_log),
    });
    let result_bytes = serde_json::to_vec(&result_doc).unwrap();
    write_priv(
        &results_root.join(format!("{action_id}.json")),
        &result_bytes,
    );
    write_priv(&results_root.join(format!("{action_id}.log")), build_log);

    let obs_doc = json!({
        "receipt": {
            "action_id": action_id.to_string(),
            "job": "forge-native-candidate",
            "build_number": 7,
            "queue_id": 11,
            "check_receipt_sha256": sha256_hex(&result_bytes),
            "log_sha256": sha256_hex(build_log),
        }
    });
    write_priv(
        &action_dir.join("observation.json"),
        &serde_json::to_vec(&obs_doc).unwrap(),
    );

    let sessions = ScriptedSessionProvider::new();
    sessions.on_sql(
        "forge_coding_worker_api.read_native_delivery_context",
        ScriptedReply::json_col(json!({
            "version": 1,
            "source_task_id": uid.to_string(),
            "source_attempt_id": aid.to_string(),
            "review_id": rev_id.to_string(),
            "feedback_id": fb_id.to_string(),
            "feedback_sha256": fb_sha,
            "candidate_commit": tested,
            "gate_manifest_sha256": gate_sha,
            "delivery_failure": delivery_failure,
        })),
    );
    let mut bcp = BuildContextProvider::new(api(&sessions), &state_root, &results_root)
        .with_expected_root_uid(euid);
    let blease = Lease {
        task_id: uid.to_string(),
        project_alias: "homelab".into(),
        base_revision: main_rev,
        mode: "implement".into(),
        agent_profile: "codex-primary".into(),
        prompt: "fix".into(),
        acceptance_criteria: "ok".into(),
        recipe: json!({}),
        attempt_id: aid.to_string(),
        attempt_token: Uuid::new_v4().to_string(),
        worker_id: "w1".into(),
        incarnation: Uuid::new_v4().to_string(),
        lease_expires_at: "2026-12-05T13:00:00Z".into(),
        deadline_at: "2026-12-05T13:00:00Z".into(),
        unit_name: "u1".into(),
        task_kind: "feature".into(),
        defect: None,
        resume_workspace_digest: None,
        resume_attempt_id: None,
        plan_decision_id: None,
        feedback_id: Some(fb_id.to_string()),
        feedback_sha256: Some(fb_sha.clone()),
        repair_source_review_id: None,
        repair_candidate_commit: None,
        scope_plan_decision_id: None,
        parent_task_id: None,
        workflow_id: Some(wid.to_string()),
        workflow_review_id: None,
        review_target_sha256: None,
        workflow_feedback_review_id: None,
        workflow_feedback_sha256: None,
    };
    let fb_ctx = forge_work::worker::contexts::ReviewContext {
        content: fb_bytes,
        feedback_id: Some(fb_id.to_string()),
        sha256: fb_sha,
        finding_ids: vec![],
        legacy_resume_note: String::new(),
        author_handoff: None,
        build: None,
    };
    let built = match bcp.acquire(&blease, &fb_ctx) {
        Ok(Some(built)) => built,
        Ok(None) => panic!("expected build context"),
        Err(crate::manager::strategies::context::context_providers::BuildFailure::Io(e)) => {
            panic!("unexpected io failure: {e}")
        }
        Err(crate::manager::strategies::context::context_providers::BuildFailure::Invalid(m)) => {
            panic!("unexpected invalid failure: {m}")
        }
    };
    assert!(!built.log.is_empty());

    // 4. boot::worker_contexts factories
    let wcfg: forge_work::worker::config::WorkerConfig =
        forge_work::worker::config::parse_config(&worker_cfg_doc).unwrap();
    let sessions_arc = sessions.clone();
    let connect: crate::boot::worker_contexts::ConnectFn = Arc::new(move || Ok(api(&sessions_arc)));
    assert!(crate::boot::worker_contexts::peer_context_factory(connect.clone())(&wcfg).is_some());
    assert!(crate::boot::worker_contexts::review_context_factory(connect.clone())(&wcfg).is_some());
    assert!(crate::boot::worker_contexts::workspace_factory(connect)(&wcfg).is_ok());
}
