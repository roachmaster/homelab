//! Internal Batch 6B offline coverage for `native_jenkins`, `git_prepare`,
//! and `post_merge_provider`.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::atomic::AtomicBool;

use crate::worker::config::parse_config as parse_worker_config;
use crate::worker::error::WorkerError;
use crate::worker::lease::Lease;
use crate::worker::ports_runtime::SupervisorPort;
use crate::worker::review_candidate::ReviewedCandidateProvider;
use crate::worker::review_ports::{NativeCiPort, ReviewSnapshot, SnapshotFileData};
use crate::worker::types::{Invocation, StopProof};
use serde_json::{json, Value};

use crate::publication::ci_contract::SCOPED_PROFILE;
use crate::publication::durable_files::{durable_json, effective_uid};
use crate::publication::native_jenkins::{NativeCiStorePort, NativeJenkinsVerification};
use crate::publication::post_merge::PostMergeProviderPort;
use crate::publication::post_merge_provider::PostMergeVerificationProvider;
use crate::publication::publication_clients::{
    BranchSyncRecord, CommandExecutor, GitRepositoryProvider, ProviderError as SnapErr,
    ProviderResult as SnapRes, PublicationBranchPort, PublicationError, PublicationResult,
};
use crate::publication::publication_config::{parse_config, PublicationConfig};
use crate::publication::trusted_delivery::{DeliveryConfig, ForgeJenkinsPort, PARAMETERS};
use crate::publication::trusted_delivery_provider::TrustedDeliveryPort;

#[derive(Clone)]
struct ExecScript {
    head: String,
    main: String,
    rebase_fail: bool,
    merge_fail: bool,
}

impl CommandExecutor for ExecScript {
    fn execute(
        &mut self,
        argv: &[String],
        _: &[(String, String)],
        _: Option<&Path>,
        _: Option<&[u8]>,
        _: f64,
    ) -> PublicationResult<Vec<u8>> {
        if argv.iter().any(|a| a == "rev-parse") {
            if argv.iter().any(|a| a == "FETCH_HEAD") {
                return Ok(format!("{}\n", self.main).into_bytes());
            }
            if argv.iter().any(|a| a.ends_with("^{tree}")) {
                return Ok(format!("{}\n", "c".repeat(40)).into_bytes());
            }
            return Ok(format!("{}\n", self.head).into_bytes());
        }
        if argv.iter().any(|a| a == "merge-base") {
            return Ok(format!("{}\n", self.main).into_bytes());
        }
        if argv.iter().any(|a| a == "rebase") && self.rebase_fail {
            return Err(PublicationError::new("rebase_failed"));
        }
        if argv.iter().any(|a| a == "merge") && self.merge_fail {
            return Err(PublicationError::new("merge_failed"));
        }
        if argv.iter().any(|a| a == "ls-tree") {
            return Ok(Vec::new());
        }
        if argv.iter().any(|a| a == "ls-remote") {
            return Ok(format!("{}\trefs/heads/main\n", self.main).into_bytes());
        }
        if argv.iter().any(|a| a == "symbolic-ref") {
            return Ok(b"refs/heads/feature/x\n".to_vec());
        }
        if argv.iter().any(|a| a == "status") {
            return Ok(b"UU conflict.rs\0".to_vec());
        }
        Ok(Vec::new())
    }
}

struct BranchStub {
    syncs: Vec<BranchSyncRecord>,
}

impl PublicationBranchPort for BranchStub {
    fn verify_owner(&mut self, _: &Value) -> SnapRes<()> {
        Ok(())
    }
    fn record_sync(&mut self, rec: &BranchSyncRecord) -> SnapRes<()> {
        self.syncs.push(rec.clone());
        Ok(())
    }
}

struct CiStore {
    active: bool,
    renew_ok: bool,
}

impl NativeCiStorePort for CiStore {
    fn review_renew(&mut self, _: &Value) -> PublicationResult<bool> {
        Ok(self.renew_ok)
    }
    fn native_ci_acquire_context(&mut self, _: &Value) -> PublicationResult<Value> {
        Ok(json!({
            "active": self.active,
            "workflow_id": "11111111-1111-4111-8111-111111111111",
            "correlation_id": "22222222-2222-4222-8222-222222222222",
        }))
    }
    fn native_ci_binding(&mut self, _: &Value) -> PublicationResult<Value> {
        Ok(json!({}))
    }
    fn native_branch_published(&mut self, _: &Value, _: &Value) -> PublicationResult<Value> {
        Ok(json!({"event_id": "33333333-3333-4333-8333-333333333333"}))
    }
    fn native_agent_branch_published(&mut self, _: &Value, _: &Value) -> PublicationResult<Value> {
        Ok(json!({"event_id": "44444444-4444-4444-8444-444444444444"}))
    }
    fn task_branch_scope(&mut self, _: &str, _: &str) -> PublicationResult<Option<Value>> {
        Ok(None)
    }
    fn record_jenkins_stage_evidence(
        &mut self,
        _: &Value,
        _: &[Value],
    ) -> PublicationResult<Value> {
        Ok(json!({}))
    }
}

struct NoopSup;
impl SupervisorPort for NoopSup {
    fn enforces_coding_sandbox(&self) -> bool {
        true
    }
    fn argv(&mut self, _: &Lease, _: &Invocation) -> Result<Vec<String>, WorkerError> {
        Ok(Vec::new())
    }
    fn proof(&mut self, _: &str) -> Result<StopProof, WorkerError> {
        Err(WorkerError::result_mismatch())
    }
    fn stop(&mut self, u: &str) -> Result<StopProof, WorkerError> {
        Ok(StopProof {
            unit_name: u.into(),
            scope_stopped: true,
            source: "stub".into(),
            checked_at: "2026-01-01T00:00:00Z".into(),
        })
    }
}

fn build_cfgs(root: &Path, branch_first: bool) -> (PublicationConfig, DeliveryConfig) {
    let wcfg = parse_worker_config(&json!({
        "worker_id": "worker-1",
        "owner": "owner-1",
        "database": {"host": "/run/postgresql", "port": 5432, "name": "forge_agent", "user": "forge_coding_worker"},
        "account": {"user": "forgeqa", "uid": effective_uid(), "gid": 1001, "home": root.join("home")},
        "workspace_root": root.join("workspaces"),
        "state_root": root.join("state"),
        "projects": {"homelab": root.join("repo")},
        "profiles": {"codex": {"backend": "codex", "model": "fixture", "modes": ["plan", "review"]}},
        "binaries": {"codex": "/usr/bin/false"},
        "autonomous_projects": ["homelab"],
    }))
    .unwrap();
    let jcfg = root.join("jenkins.json");
    let jbin = root.join("jenkins-bin");
    let ver = root.join("verifier");
    std::fs::create_dir_all(root.join("repo")).unwrap();
    std::fs::write(&jbin, b"#!/bin/sh\n").unwrap();
    std::fs::write(&ver, b"#!/usr/bin/env python3\n").unwrap();
    durable_json(
        &jcfg,
        &json!({
            "endpoint": "http://127.0.0.1:18084/",
            "allow_mutations": true,
            "observed_parameters": PARAMETERS,
        }),
        0o600,
    )
    .unwrap();
    let plan = crate::publication::ci_contract::CiGateContractFactory::new(SCOPED_PROFILE)
        .unwrap()
        .create()
        .plan("main")
        .unwrap();
    let pub_cfg = parse_config(
        &json!({
            "worker_config": root.join("w.json"),
            "repositories": {"homelab": "roachmaster/homelab"},
            "github_config_dir": root.join("home/.config/gh"),
            "hosted_provider": "jenkins",
            "jenkins_verification_profile": SCOPED_PROFILE,
            "jenkins_verification_scope": "main",
            "checks": plan.checks,
            "required_hosted_checks": plan.required_hosted_checks(),
            "jenkins_delivery_config": root.join("d.json"),
            "native_delivery_mode": if branch_first { "branch-first-v1" } else { "legacy-main-v1" },
            "branch_policy": crate::worker::agent_branch::PERSISTENT_BRANCH_POLICY,
        }),
        &wcfg,
        None,
    )
    .unwrap();
    let dcfg = DeliveryConfig::parse(&json!({
        "owner": "owner-1",
        "worker_id": "w1",
        "database": {"host": "/var/run/postgresql", "port": 5432, "name": "forge_agent", "user": "forge_coding_reconciler"},
        "projects": {"homelab": {"repository": "roachmaster/homelab", "canonical_repo": root.join("canon")}},
        "state_root": root.join("state"),
        "spool_root": root.join("spool"),
        "results_root": root.join("results"),
        "github_config_dir": root.join("home/.config/gh"),
        "jenkins_binary": jbin,
        "jenkins_binary_sha256": crate::canonical::sha256_hex(b"#!/bin/sh\n"),
        "jenkins_config": jcfg,
        "verifier": ver,
        "verification_profile": SCOPED_PROFILE,
    }))
    .unwrap();
    (pub_cfg, dcfg)
}

#[test]
fn git_prepare_native_jenkins_and_post_merge_cover_offline_branches() {
    let root = std::env::temp_dir().join(format!("fpub-6b-int-{}", uuid::Uuid::new_v4()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let (pub_cfg, dcfg) = build_cfgs(&root, true);

    // GitRepositoryProvider::prepare rebase-conflict recovery branch
    let branch_port = Box::new(BranchStub { syncs: Vec::new() });
    let exec = ExecScript {
        head: "a".repeat(40),
        main: "d".repeat(40),
        rebase_fail: true,
        merge_fail: false,
    };
    let mut git = GitRepositoryProvider::new(
        pub_cfg.clone(),
        Box::new(exec.clone()),
        None,
        Some(branch_port),
    );
    let mut job = json!({
        "publication_id": "11111111-1111-4111-8111-111111111111",
        "task_id": "22222222-2222-4222-8222-222222222222",
        "attempt_id": "33333333-3333-4333-8333-333333333333",
        "correlation_id": "44444444-4444-4444-8444-444444444444",
        "project_alias": "homelab",
        "agent_profile": "codex",
        "base_revision": "b".repeat(40),
        "candidate_commit": "a".repeat(40),
        "candidate_tree": "c".repeat(40),
        "workspace_digest": "e".repeat(64),
        "branch_name": "feature/codex",
        "persistent_branch": true,
    });
    assert!(git
        .sync_agent_cache_clone("homelab", "codex", "feature/codex", "url", None, None)
        .is_ok());
    let snap = ReviewSnapshot {
        files: vec![SnapshotFileData {
            path: "README.md".into(),
            kind: "file".into(),
            data: b"hi".to_vec(),
            executable: false,
        }],
        workspace_digest: "e".repeat(64),
    };
    let _ = git.prepare(&job, &snap);

    // PostMergeVerificationProvider scope/prepare/verify/cancel error paths via trait
    let mut pm = PostMergeVerificationProvider::new(TrustedDeliveryPort::new(
        dcfg.clone(),
        ForgeJenkinsPort::new(dcfg.clone(), Box::new(exec.clone()), None),
        Box::new(exec.clone()),
        None,
    ))
    .unwrap();
    let req_fn: crate::publication::delivery_stores::RequireLease<'_> = &|| Ok(());
    assert!(pm.prepare(&json!({"owner_id": "wrong"}), req_fn).is_err());
    let bad_pm_job = json!({
        "post_merge_id": "11111111-1111-4111-8111-111111111111",
        "owner_id": "owner-1",
        "project_alias": "homelab",
        "workflow_id": "22222222-2222-4222-8222-222222222222",
        "merge_commit": "a".repeat(40),
        "merge_tree": "c".repeat(40),
        "correlation_id": "33333333-3333-4333-8333-333333333333",
        "verification_attempt_id": "44444444-4444-4444-8444-444444444444",
    });
    assert!(pm.verify(&bad_pm_job, &json!({}), req_fn).is_err());
    assert!(pm.cancel(&bad_pm_job, &json!({}), req_fn).is_err());

    // NativeJenkinsVerification prepare & publish_source inactive/error branches
    let git2 = GitRepositoryProvider::new(pub_cfg.clone(), Box::new(exec.clone()), None, None);
    let cands = ReviewedCandidateProvider::new(
        pub_cfg.state_root().join("reviews"),
        json!(pub_cfg.checks),
        json!(pub_cfg.required_hosted_checks),
        SCOPED_PROFILE.to_string(),
        BTreeMap::new(),
        Box::new(GitRepositoryProvider::new(
            pub_cfg.clone(),
            Box::new(exec.clone()),
            None,
            None,
        )),
        None,
    );
    let deliv = TrustedDeliveryPort::new(
        dcfg.clone(),
        ForgeJenkinsPort::new(dcfg.clone(), Box::new(exec.clone()), None),
        Box::new(exec),
        None,
    );
    let mut nj = NativeJenkinsVerification::new(
        pub_cfg,
        Box::new(CiStore {
            active: true,
            renew_ok: true,
        }),
        git2,
        cands,
        deliv,
        Box::new(NoopSup),
    )
    .unwrap();
    job["review_id"] = json!("55555555-5555-4555-8555-555555555555");
    job["owner_id"] = json!("owner-1");
    job["workflow_id"] = json!("11111111-1111-4111-8111-111111111111");
    job["integration_base"] = json!("d".repeat(40));
    job["gate_manifest_sha256"] = json!("e".repeat(64));
    assert!(nj.publish_source(&job, &root.join("repo"), None).is_err());
    assert!(nj.quiesce(&job).is_ok());
    assert!(nj
        .run_native(&job, &root.join("repo"), &AtomicBool::new(false))
        .is_err());
    let _ = nj.failure_context(&job);
    let _ = nj.publication_job(&job);
    let _ = nj.build_reference(&job);
    let _ = nj.observe_native(&job);
    let _ = nj.reconcile_once(5);
    assert!(
        NativeCiPort::prepare_identity(&mut nj, &job, &root.join("repo"))
            .unwrap()
            .is_none()
    );

    let _ = effective_uid();
    let _ = std::marker::PhantomData::<SnapErr>;
    let _ = std::fs::remove_dir_all(&root);
}
