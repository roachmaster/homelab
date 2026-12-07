//! Offline coverage tests for `native_jenkins` (`prepare`, `publish`, `run_loop`,
//! `factory`, `bridges`, `spool`, and `SharedNativeCi`).

use std::collections::{BTreeMap, HashSet, VecDeque};
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use crate::canonical::sha256_hex;
use crate::worker::agent_branch::{
    AgentBranchPolicy, AgentBranchProvider, BranchError, BranchProviderPort,
    PERSISTENT_BRANCH_POLICY,
};
use crate::worker::config::parse_config as parse_worker_config;
use crate::worker::error::WorkerError;
use crate::worker::lease::Lease;
use crate::worker::ports_runtime::SupervisorPort;
use crate::worker::review_candidate::ReviewedCandidateProvider;
use crate::worker::review_ports::{ChecksPort, HostedChecksPort, NativeCiPort};
use crate::worker::types::{Invocation, StopProof};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::publication::ci_contract::LEGACY_PROFILE;
use crate::publication::durable_files::{durable_json, effective_uid};
use crate::publication::merge::{MergeBranchPort, MergeNativeCiPort};
use crate::publication::native_jenkins::{
    create_native_jenkins, BranchProviderObject, NativeCiStorePort, NativeJenkinsOptions,
    NativeJenkinsVerification, SharedNativeCi,
};
use crate::publication::publication_clients::{
    BranchSyncRecord, CommandExecutor, GitHubPullRequestClient, GitRepositoryProvider,
    ProviderError, PublicationBranchPort, PublicationError, PublicationResult,
};
use crate::publication::publication_config::{parse_config, PublicationConfig};
use crate::publication::trusted_delivery::{
    DeliveryConfig, ForgeJenkinsPort, SourceArtifactRejected,
};
use crate::publication::trusted_delivery_provider::TrustedDeliveryPort;

struct ScriptExec {
    head: String,
    tree: String,
    bundle_heads: String,
    fail_push: bool,
    remote_head: Option<String>,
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
        if argv.iter().any(|a| a == "api") {
            return Ok(serde_json::to_vec(&json!([])).unwrap());
        }
        if argv.iter().any(|a| a == "ls-remote") {
            if let Some(sha) = &self.remote_head {
                return Ok(format!("{sha}\trefs/heads/feature/test\n").into_bytes());
            }
            return Ok(Vec::new());
        }
        if argv.iter().any(|a| a == "push") && self.fail_push {
            return Err(PublicationError::new("git_push_failed"));
        }
        if argv.iter().any(|a| a == "rev-parse") {
            if argv.iter().any(|a| a.ends_with("^{tree}")) {
                return Ok(format!("{}\n", self.tree).into_bytes());
            }
            return Ok(format!("{}\n", self.head).into_bytes());
        }
        if argv.iter().any(|a| a == "cat-file") {
            return Ok(b"commit 0\n".to_vec());
        }
        if argv.iter().any(|a| a == "list-heads") {
            return Ok(self.bundle_heads.clone().into_bytes());
        }
        if argv.iter().any(|a| a == "create") {
            if let Some(bundle) = argv.iter().rev().nth(1) {
                if bundle.ends_with(".bundle") {
                    std::fs::write(bundle, b"v2 git bundle\n").unwrap();
                }
            }
            return Ok(Vec::new());
        }
        Ok(Vec::new())
    }
}

struct StubCiStore {
    active: bool,
    renew_ok: bool,
    binding_resp: Value,
    events: VecDeque<Value>,
}

impl NativeCiStorePort for StubCiStore {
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
        Ok(self.binding_resp.clone())
    }
    fn native_branch_published(&mut self, _: &Value, _: &Value) -> PublicationResult<Value> {
        Ok(self.events.pop_front().unwrap_or_else(|| {
            json!({
                "event_id": "33333333-3333-4333-8333-333333333333",
                "correlation_id": "22222222-2222-4222-8222-222222222222",
            })
        }))
    }
    fn native_agent_branch_published(&mut self, _: &Value, _: &Value) -> PublicationResult<Value> {
        Ok(json!({
            "event_id": "44444444-4444-4444-8444-444444444444",
            "correlation_id": "22222222-2222-4222-8222-222222222222",
        }))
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
    fn stop(&mut self, unit: &str) -> Result<StopProof, WorkerError> {
        Ok(StopProof {
            unit_name: unit.to_string(),
            scope_stopped: true,
            source: "stub".into(),
            checked_at: "2026-01-01T00:00:00Z".into(),
        })
    }
}

struct StubGitArt;
impl crate::publication::artifact_source::GitArtifactGitPort for StubGitArt {
    fn run_git(&self, _: &Path, _: &[&str], _: f64) -> Result<Vec<u8>, String> {
        Ok(Vec::new())
    }
}

struct StubBranchPort {
    conflict: bool,
}

impl BranchProviderPort for StubBranchPort {
    fn task_branch_scope(&mut self, _: &str, _: &str) -> Result<Option<Value>, BranchError> {
        Ok(Some(json!({"agent_profile": "codex-primary"})))
    }
    fn agent_branch_acquire(
        &mut self,
        project_alias: &str,
        agent_profile: &str,
        branch_name: &str,
        branch_scope: &str,
        scope_kind: &str,
        scope_id: &str,
        root_task_id: &str,
        task_id: &str,
        _review_id: Option<&str>,
        _publication_id: Option<&str>,
    ) -> Result<Value, BranchError> {
        if self.conflict {
            return Err(BranchError::Store("ownership_conflict".into()));
        }
        Ok(json!({
            "acquired": true,
            "project_alias": project_alias,
            "agent_profile": agent_profile,
            "branch_name": branch_name,
            "branch_scope": branch_scope,
            "scope_kind": scope_kind,
            "scope_id": scope_id,
            "root_task_id": root_task_id,
            "task_id": task_id,
            "reservation_epoch": 3,
            "head_commit_sha": "a".repeat(40),
            "active_candidate_commit": "a".repeat(40),
            "reentrant": false,
        }))
    }
    fn agent_branch_verify_owner(
        &mut self,
        _: &str,
        _: &str,
        _: &str,
        _: &str,
        _: i64,
    ) -> Result<Value, BranchError> {
        if self.conflict {
            return Err(BranchError::Store("ownership_conflict".into()));
        }
        Ok(json!({"valid": true}))
    }
    fn agent_branch_get(&mut self, _: &str, _: &str) -> Result<Option<Value>, BranchError> {
        Ok(None)
    }
    fn agent_branch_record_publication(
        &mut self,
        _: &str,
        _: &str,
        _: &str,
        _: &str,
        _: i64,
        _: Option<&str>,
        _: Option<&str>,
        _: Option<&str>,
    ) -> Result<Value, BranchError> {
        Ok(json!({"recorded": true}))
    }
    fn agent_branch_upsert(
        &mut self,
        _project_alias: &str,
        agent_profile: &str,
        branch_name: &str,
        _branch_scope: &str,
        _head_commit_sha: Option<&str>,
        _fetched_main_sha: Option<&str>,
        _fetched_main_at: Option<&str>,
        _sync_status: Option<&str>,
        _conflict_paths: Option<Vec<String>>,
        _cache_status: Option<&str>,
        _last_task_id: Option<&str>,
        _last_correlation_id: Option<&str>,
    ) -> Result<Value, BranchError> {
        Ok(json!({"agent_profile": agent_profile, "branch_name": branch_name}))
    }
    fn agent_branch_set_blocker(
        &mut self,
        _: &str,
        _: &str,
        _: &str,
        _: &str,
        _: i64,
        _: Option<&str>,
    ) -> Result<Value, BranchError> {
        Ok(json!({"valid": true}))
    }
    fn agent_branch_release(
        &mut self,
        _: &str,
        _: &str,
        _: &str,
        _: &str,
        _: i64,
        _: &str,
        _: bool,
        _: Option<&str>,
    ) -> Result<Value, BranchError> {
        Ok(json!({"released": true, "valid": true}))
    }
}

fn fixture_configs(root: &Path) -> (PublicationConfig, DeliveryConfig) {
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
    let pub_cfg = parse_config(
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
    std::fs::create_dir_all(&deliv_cfg.state_root).unwrap();
    (pub_cfg, deliv_cfg)
}

fn make_exec(exec: &ScriptExec) -> Box<dyn CommandExecutor> {
    Box::new(ScriptExec {
        head: exec.head.clone(),
        tree: exec.tree.clone(),
        bundle_heads: exec.bundle_heads.clone(),
        fail_push: exec.fail_push,
        remote_head: exec.remote_head.clone(),
    })
}

fn build_nj(
    pub_cfg: PublicationConfig,
    deliv_cfg: DeliveryConfig,
    exec: ScriptExec,
    store: StubCiStore,
) -> NativeJenkinsVerification {
    let jport = ForgeJenkinsPort::new(deliv_cfg.clone(), make_exec(&exec), None);
    let tport = TrustedDeliveryPort::new(deliv_cfg, jport, make_exec(&exec), None);
    let git = GitRepositoryProvider::new(pub_cfg.clone(), make_exec(&exec), None, None);
    let cand_git = GitRepositoryProvider::new(pub_cfg.clone(), make_exec(&exec), None, None);
    let candidates = ReviewedCandidateProvider::new(
        pub_cfg.state_root().join("reviews"),
        json!(pub_cfg.checks),
        json!(pub_cfg.required_hosted_checks),
        LEGACY_PROFILE.to_string(),
        BTreeMap::new(),
        Box::new(cand_git),
        None,
    );
    NativeJenkinsVerification::new(
        pub_cfg,
        Box::new(store),
        git,
        candidates,
        tport,
        Box::new(StubSup),
    )
    .unwrap()
}

fn persistent_policy() -> AgentBranchPolicy {
    AgentBranchPolicy::new(
        PERSISTENT_BRANCH_POLICY,
        BTreeMap::from([("codex-primary".into(), "feature/codex".into())]),
        BTreeMap::new(),
        HashSet::new(),
    )
    .unwrap()
}

#[test]
fn bridges_cover_reservation_conflicts_and_provider_adapters() {
    let mut provider =
        AgentBranchProvider::new(persistent_policy(), StubBranchPort { conflict: false });
    assert!(BranchProviderObject::persistent_enabled(&provider));
    assert!(
        BranchProviderObject::resolve_scope_for_job(&mut provider, &json!({}))
            .unwrap()
            .is_none()
    );
    assert_eq!(
        BranchProviderObject::branch_for_profile(&provider, "homelab", "codex-primary").unwrap(),
        "feature/codex"
    );
    let rec = BranchProviderObject::record_cache_sync(
        &mut provider,
        "homelab",
        "codex-primary",
        "feature/codex",
        "hit_branch",
        None,
        None,
    )
    .unwrap();
    assert_eq!(rec["branch_name"], "feature/codex");

    let job = json!({
        "project_alias": "homelab",
        "agent_profile": "codex-primary",
        "task_id": "55555555-5555-4555-8555-555555555555",
        "root_task_id": "55555555-5555-4555-8555-555555555555",
    });
    let res = BranchProviderObject::acquire(&mut provider, &job, None, None)
        .unwrap()
        .unwrap();
    let val = crate::publication::native_jenkins::reservation_value_pub(&res);
    assert_eq!(val["branch_name"], "feature/codex");
    BranchProviderObject::record_publication(
        &mut provider,
        &res,
        None,
        Some("https://github.com/a/b/pull/1"),
        None,
    )
    .unwrap();

    PublicationBranchPort::record_sync(
        &mut provider,
        &BranchSyncRecord {
            project_alias: "homelab".into(),
            agent_profile: "codex-primary".into(),
            branch_name: Some("feature/codex".into()),
            ..Default::default()
        },
    )
    .unwrap();
    PublicationBranchPort::verify_owner(&mut provider, &val).unwrap();
    assert!(MergeBranchPort::persistent_enabled(&provider));
    assert!(MergeBranchPort::verify_merge_owner(&mut provider, &job).is_err());
    let merge_res = crate::publication::merge::MergeReservation {
        agent_profile: "codex-primary".into(),
        branch_name: "feature/codex".into(),
        raw: val,
    };
    MergeBranchPort::release(
        &mut provider,
        &merge_res,
        "merged",
        true,
        Some(&"a".repeat(40)),
    )
    .unwrap();

    let rej = SourceArtifactRejected {
        code: "bad".into(),
        candidate_commit: "1".repeat(40),
        candidate_tree: "2".repeat(40),
        prepared_tree: "3".repeat(40),
        rejections: Vec::new(),
        rejected_count: 0,
    };
    assert!(!crate::publication::native_jenkins::is_ownership_conflict(
        &ProviderError::SourceArtifacts(Box::new(rej))
    ));
    assert!(crate::publication::native_jenkins::is_ownership_conflict(
        &ProviderError::Other("BranchOwnershipConflict: x".into())
    ));
    assert!(crate::publication::native_jenkins::is_ownership_conflict(
        &ProviderError::Publication(PublicationError::new("branch_owner_changed"))
    ));
    assert!(PublicationBranchPort::verify_owner(&mut provider, &json!({})).is_err());

    let root = std::env::temp_dir().join(format!("fpub-br-{}", Uuid::new_v4()));
    let (pub_cfg, _) = fixture_configs(&root);
    let mut pr = GitHubPullRequestClient::new(
        pub_cfg,
        Box::new(ScriptExec {
            head: "a".repeat(40),
            tree: "b".repeat(40),
            bundle_heads: String::new(),
            fail_push: false,
            remote_head: None,
        }),
    );
    let summary = BranchProviderObject::reconcile_reservations(
        &mut provider,
        &mut pr,
        &HashSet::from(["homelab".into()]),
    )
    .unwrap();
    assert!(summary.is_object());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn native_jenkins_factory_validates_config_and_ports_handle_requests() {
    let root = std::env::temp_dir().join(format!("fpub-fac-{}", Uuid::new_v4()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let (mut pub_cfg, deliv_cfg) = fixture_configs(&root);
    let exec = ScriptExec {
        head: "a".repeat(40),
        tree: "b".repeat(40),
        bundle_heads: String::new(),
        fail_push: false,
        remote_head: None,
    };

    let make_opts = || NativeJenkinsOptions {
        client: None,
        stop: Some(Arc::new(AtomicBool::new(false))),
        emitter: None,
        event_lookup: None,
        jenkins_instance: Some("ci-1".into()),
        identity_provider: None,
        branch_provider: None,
        observer: None,
        jenkins_execute: make_exec(&exec),
        execute: make_exec(&exec),
        git_port: Arc::new(StubGitArt),
    };
    let make_git = |cfg: &PublicationConfig| {
        GitRepositoryProvider::new(cfg.clone(), make_exec(&exec), None, None)
    };
    let make_cand = |cfg: &PublicationConfig| {
        ReviewedCandidateProvider::new(
            cfg.state_root().join("reviews"),
            json!(cfg.checks),
            json!(cfg.required_hosted_checks),
            LEGACY_PROFILE.to_string(),
            BTreeMap::new(),
            Box::new(GitRepositoryProvider::new(
                cfg.clone(),
                make_exec(&exec),
                None,
                None,
            )),
            None,
        )
    };
    let store = || {
        Box::new(StubCiStore {
            active: true,
            renew_ok: true,
            binding_resp: json!({}),
            events: VecDeque::new(),
        })
    };

    assert!(create_native_jenkins(
        &pub_cfg,
        store(),
        make_git(&pub_cfg),
        make_cand(&pub_cfg),
        Box::new(StubSup),
        make_opts()
    )
    .is_err());

    let cfg_path = root.join("delivery.json");
    durable_json(&cfg_path, &json!({
        "owner": "fixture-owner",
        "worker_id": "worker-1",
        "verification_profile": LEGACY_PROFILE,
        "database": {"host": "/var/run/postgresql", "port": 5432, "name": "forge_agent", "user": "forge_coding_reconciler"},
        "projects": {"homelab": {"repository": "fixture/project", "canonical_repo": root.join("repo")}},
        "state_root": root.join("deliv-state"),
        "spool_root": root.join("spool"),
        "results_root": root.join("results"),
        "github_config_dir": root.join("home/.config/gh"),
        "jenkins_binary": root.join("jenkins"),
        "jenkins_binary_sha256": sha256_hex(b"jenk"),
        "jenkins_config": root.join("jenk_cli.json"),
        "verifier": root.join("no_verifier"),
    }), 0o600).unwrap();
    std::fs::write(root.join("jenkins"), b"jenk").unwrap();
    durable_json(
        &root.join("jenk_cli.json"),
        &json!({
            "endpoint": "http://127.0.0.1:18084/",
            "allow_mutations": true,
            "observed_parameters": crate::publication::trusted_delivery::PARAMETERS,
        }),
        0o600,
    )
    .unwrap();
    pub_cfg.jenkins_delivery_config = Some(cfg_path);
    pub_cfg.jenkins_verification_profile = "forge-sdlc-jenkins-v3".into();
    assert!(create_native_jenkins(
        &pub_cfg,
        store(),
        make_git(&pub_cfg),
        make_cand(&pub_cfg),
        Box::new(StubSup),
        make_opts()
    )
    .is_err());

    pub_cfg.jenkins_verification_profile = LEGACY_PROFILE.into();
    let shared = SharedNativeCi::new(build_nj(
        pub_cfg,
        deliv_cfg,
        exec,
        StubCiStore {
            active: false,
            renew_ok: true,
            binding_resp: json!({}),
            events: VecDeque::new(),
        },
    ));
    let mut s2 = shared.clone();
    s2.set_drain(None);
    let _ = s2.reconcile_once(5);
    assert!(ChecksPort::quiesce(&mut s2, &json!({})).is_err());
    assert!(HostedChecksPort::observe(&mut s2, &json!({})).is_err());
    assert_eq!(
        NativeCiPort::prepare_identity(&mut s2, &json!({}), &root).unwrap(),
        None
    );
    assert_eq!(
        NativeCiPort::evidence(&mut s2, &json!({"review_id": "bad"}), &root).unwrap(),
        None
    );
    assert!(NativeCiPort::identity_reference(&mut s2, &json!({})).is_err());
    assert!(MergeNativeCiPort::publication_job(&mut s2, &json!({})).is_err());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn native_jenkins_publish_and_identities_cover_offline_branches() {
    let root = std::env::temp_dir().join(format!("fpub-npr-{}", Uuid::new_v4()));
    let _ = std::fs::remove_dir_all(&root);
    let repo = root.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    let (mut pub_cfg, deliv_cfg) = fixture_configs(&root);
    let gate_digest = sha256_hex(br#"{"version":"forge-gate-manifest-v1"}"#);
    let head = "a".repeat(40);
    let tree = "b".repeat(40);
    let job = json!({
        "publication_id": "66666666-6666-4666-8666-666666666666",
        "review_id": "77777777-7777-4777-8777-777777777777",
        "task_id": "55555555-5555-4555-8555-555555555555",
        "attempt_id": "88888888-8888-4888-8888-888888888888",
        "workflow_id": "11111111-1111-4111-8111-111111111111",
        "correlation_id": "22222222-2222-4222-8222-222222222222",
        "owner_id": "fixture-owner",
        "project_alias": "homelab",
        "branch_publication_id": "77777777-7777-4777-8777-777777777777",
        "candidate_commit": head,
        "integration_base": head,
        "gate_manifest_sha256": format!("sha256:{gate_digest}"),
        "workspace": repo,
    });

    pub_cfg.native_delivery_mode = "branch-first-v1".into();
    let mut nj = build_nj(
        pub_cfg,
        deliv_cfg,
        ScriptExec {
            head: head.clone(),
            tree,
            bundle_heads: format!("{head} refs/forge/native-ci/11111111\n"),
            fail_push: false,
            remote_head: Some(head),
        },
        StubCiStore {
            active: true,
            renew_ok: true,
            binding_resp: json!({}),
            events: VecDeque::new(),
        },
    );
    nj.branch_provider = Some(Box::new(AgentBranchProvider::new(
        persistent_policy(),
        StubBranchPort { conflict: false },
    )));
    assert!(nj.publish_source(&job, &repo, None).is_err());
    assert!(nj.observe_native(&job).is_err());
    assert!(nj.install_identities(None).is_ok());
    nj.config.native_identity_protocol = "content-v2".into();
    assert!(nj.install_identities(None).is_err());
    let _ = std::fs::remove_dir_all(&root);
}
