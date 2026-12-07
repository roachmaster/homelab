//! Offline coverage tests for `native_jenkins` (`prepare`, `publish`, `mod`),
//! `post_merge_provider`, and `artifact_source`.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::atomic::AtomicBool;

use crate::worker::config::parse_config as parse_worker_config;
use crate::worker::error::WorkerError;
use crate::worker::lease::Lease;
use crate::worker::ports_runtime::SupervisorPort;
use crate::worker::review_candidate::ReviewedCandidateProvider;
use crate::worker::types::{Invocation, StopProof};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::publication::artifact_source::{
    ArtifactSource, ArtifactSourceConfig, ArtifactSourceFactory, DirectoryArtifactSource,
    DirectorySourceConfig, MemoryArtifactSource, MemorySourceConfig, SourceLimits,
};
use crate::publication::ci_contract::LEGACY_PROFILE;
use crate::publication::durable_files::{durable_json, effective_uid};
use crate::publication::native_jenkins::{NativeCiStorePort, NativeJenkinsVerification};
use crate::publication::post_merge_provider::PostMergeVerificationProvider;
use crate::publication::publication_clients::{
    CommandExecutor, GitRepositoryProvider, PublicationResult,
};
use crate::publication::trusted_delivery::{DeliveryConfig, ForgeJenkinsPort};
use crate::publication::trusted_delivery_provider::TrustedDeliveryPort;

struct ScriptExec {
    head: String,
    tree: String,
}

impl CommandExecutor for ScriptExec {
    fn execute(
        &mut self,
        argv: &[String],
        _env: &[(String, String)],
        _cwd: Option<&Path>,
        _data: Option<&[u8]>,
        _timeout_seconds: f64,
    ) -> PublicationResult<Vec<u8>> {
        if argv.iter().any(|a| a == "rev-parse") {
            return Ok(format!("{}\n", self.head).into_bytes());
        }
        if argv.iter().any(|a| a.ends_with("^{tree}")) {
            return Ok(format!("{}\n", self.tree).into_bytes());
        }
        if argv.iter().any(|a| a == "cat-file") {
            return Ok(b"commit 0\n".to_vec());
        }
        Ok(Vec::new())
    }
}

struct ScriptCiStore {
    active: bool,
    renew_ok: bool,
}

impl NativeCiStorePort for ScriptCiStore {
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
        Ok(json!({}))
    }
    fn native_agent_branch_published(&mut self, _: &Value, _: &Value) -> PublicationResult<Value> {
        Ok(json!({}))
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

struct StubSup;
impl SupervisorPort for StubSup {
    fn enforces_coding_sandbox(&self) -> bool {
        true
    }
    fn argv(&mut self, _: &Lease, _: &Invocation) -> Result<Vec<String>, WorkerError> {
        Ok(Vec::new())
    }
    fn proof(&mut self, _: &str) -> Result<StopProof, WorkerError> {
        Err(WorkerError::result_mismatch())
    }
    fn stop(&mut self, _: &str) -> Result<StopProof, WorkerError> {
        Err(WorkerError::result_mismatch())
    }
}

#[test]
fn artifact_source_factory_covers_memory_and_directory_modes() {
    let mem = MemorySourceConfig::new(
        vec![("sub/hello.txt".into(), "100644".into(), b"hello\n".to_vec())],
        SourceLimits::default(),
    )
    .unwrap();
    let src = ArtifactSourceFactory::new(ArtifactSourceConfig::Memory(mem.clone()), None)
        .unwrap()
        .create();
    assert!(matches!(src, ArtifactSource::Memory(_)));
    let manifest = MemoryArtifactSource { config: mem }.acquire().unwrap();
    assert!(!manifest.entries.is_empty());

    let root = std::env::temp_dir().join(format!("fpub-art-{}", Uuid::new_v4()));
    let _ = std::fs::remove_dir_all(&root);
    let src_dir = root.join("src");
    std::fs::create_dir_all(src_dir.join("nested")).unwrap();
    std::fs::write(src_dir.join("nested/a.rs"), b"pub fn x() {}\n").unwrap();
    let dir_cfg = DirectorySourceConfig::new(src_dir, SourceLimits::default()).unwrap();
    let manifest2 = DirectoryArtifactSource { config: dir_cfg }
        .acquire()
        .unwrap();
    assert_eq!(manifest2.entries.len(), 1);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn native_jenkins_publish_and_prepare_reject_inactive_and_stopped_scopes() {
    let root = std::env::temp_dir().join(format!("fpub-nj2-{}", Uuid::new_v4()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();

    let worker = parse_worker_config(&json!({
        "worker_id": "worker-1",
        "owner": "fixture-owner",
        "database": {"host": "/run/postgresql", "port": 5432, "name": "forge_agent", "user": "forge_coding_worker"},
        "account": {"user": "forgeqa", "uid": effective_uid(), "gid": 1001, "home": root.join("home")},
        "workspace_root": root.join("workspaces"),
        "state_root": root.join("state"),
        "projects": {"homelab": root.join("repo")},
        "profiles": {"codex-primary": {"backend": "codex", "model": "fixture", "modes": ["plan", "review"]}},
        "binaries": {"codex": "/usr/bin/false"},
        "autonomous_projects": ["homelab"],
    }))
    .unwrap();
    let pub_cfg = crate::publication::publication_config::parse_config(
        &json!({
            "worker_config": root.join("w.json"),
            "repositories": {"homelab": "fixture/project"},
            "github_config_dir": root.join("home/.config/gh"),
        }),
        &worker,
        None,
    )
    .unwrap();
    let deliv_cfg = DeliveryConfig::parse(&json!({
        "owner": "fixture-owner",
        "worker_id": "worker-1",
        "database": {"host": "/var/run/postgresql", "port": 5432, "name": "forge_agent", "user": "forge_coding_reconciler"},
        "projects": {"homelab": {"repository": "fixture/project", "canonical_repo": root.join("repo")}},
        "state_root": root.join("deliv-state"),
        "spool_root": root.join("spool"),
        "results_root": root.join("results"),
        "github_config_dir": root.join("home/.config/gh"),
        "jenkins_binary": root.join("jenkins"),
        "jenkins_binary_sha256": "a".repeat(64),
        "jenkins_config": root.join("jenkins.json"),
        "verifier": root.join("verify"),
    }))
    .unwrap();
    durable_json(
        &deliv_cfg.jenkins_config,
        &json!({"url": "http://127.0.0.1:8080"}),
        0o600,
    )
    .unwrap();

    let head = "a".repeat(40);
    let tree = "b".repeat(40);
    let make_nj = |active: bool, renew_ok: bool| {
        let jport = ForgeJenkinsPort::new(
            deliv_cfg.clone(),
            Box::new(ScriptExec {
                head: head.clone(),
                tree: tree.clone(),
            }),
            None,
        );
        let deliv = TrustedDeliveryPort::new(
            deliv_cfg.clone(),
            jport,
            Box::new(ScriptExec {
                head: head.clone(),
                tree: tree.clone(),
            }),
            None,
        );
        let git = GitRepositoryProvider::new(
            pub_cfg.clone(),
            Box::new(ScriptExec {
                head: head.clone(),
                tree: tree.clone(),
            }),
            None,
            None,
        );
        let cand_git = GitRepositoryProvider::new(
            pub_cfg.clone(),
            Box::new(ScriptExec {
                head: head.clone(),
                tree: tree.clone(),
            }),
            None,
            None,
        );
        let candidates = ReviewedCandidateProvider::new(
            root.join("reviews"),
            json!(pub_cfg.checks),
            json!(pub_cfg.required_hosted_checks),
            LEGACY_PROFILE.to_string(),
            BTreeMap::new(),
            Box::new(cand_git),
            None,
        );
        NativeJenkinsVerification::new(
            pub_cfg.clone(),
            Box::new(ScriptCiStore { active, renew_ok }),
            git,
            candidates,
            deliv,
            Box::new(StubSup),
        )
        .unwrap()
    };

    let job = json!({
        "owner_id": "fixture-owner",
        "project_alias": "homelab",
        "review_id": Uuid::from_u128(1).to_string(),
        "task_id": Uuid::from_u128(2).to_string(),
        "attempt_id": Uuid::from_u128(3).to_string(),
        "candidate_commit": head,
        "integration_base": tree,
        "author_attempt": {"review_id": Uuid::from_u128(1).to_string()},
    });
    assert!(make_nj(false, true)
        .publish_source(&job, &root, None)
        .is_err());
    let stop = AtomicBool::new(true);
    assert!(make_nj(true, true)
        .publish_source(&job, &root, Some(&stop))
        .is_err());
    assert!(make_nj(true, false)
        .publish_source(&job, &root, None)
        .is_err());

    let jport = ForgeJenkinsPort::new(
        deliv_cfg.clone(),
        Box::new(ScriptExec {
            head: head.clone(),
            tree: tree.clone(),
        }),
        None,
    );
    let deliv =
        TrustedDeliveryPort::new(deliv_cfg, jport, Box::new(ScriptExec { head, tree }), None);
    assert!(PostMergeVerificationProvider::new(deliv).is_err());
    let _ = std::fs::remove_dir_all(&root);
}
