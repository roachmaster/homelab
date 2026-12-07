//! Offline coverage tests for `jenkins_observer`, `publication::worker`, `native_ci_proofs`,
//! and `trusted_delivery_provider::candidate`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use crate::native_ci_postfix::{NativeCiPostfix, PostfixProofPort};
use crate::worker::config::parse_config as parse_worker_config;
use crate::worker::error::WorkerError;
use crate::worker::process_exec::{ProcessOutput, ProcessRequest};
use crate::worker::review_candidate::ReviewedCandidateProvider;
use crate::worker::review_ports::{
    ChecksPort, ReviewError, ReviewSnapshot, SnapshotPort, VerificationFailure,
    VerificationReportData,
};
use forge_core::io_client::IoClient;
use serde_json::{json, Value};
use uuid::Uuid;

use crate::publication::ci_contract::LEGACY_PROFILE;
use crate::publication::durable_files::{durable_json, effective_uid};
use crate::publication::jenkins_observer::{
    ImmutableReader, IoClientObserverExecute, JenkinsReadObserverConfig, ObserverClock,
    ObserverExecute, ObserverReader, StdMonotonicClock,
};
use crate::publication::native_ci_proofs::{
    ActivePublicationSelector, NativePostfixProof, NativePostfixProofConfig,
};
use crate::publication::publication::{PublicationClaimPort, PublicationWorker};
use crate::publication::publication_clients::{
    CommandExecutor, GitHubPullRequestClient, GitRepositoryProvider, ProviderError,
    PublicationResult,
};
use crate::publication::publication_config::parse_config;
use crate::publication::trusted_delivery::{DeliveryConfig, ForgeJenkinsPort};
use crate::publication::trusted_delivery_provider::TrustedDeliveryPort;

struct StubProcClient {
    exit_code: i32,
    timeout: bool,
}

impl IoClient for StubProcClient {
    type Request = ProcessRequest;
    type Response = ProcessOutput;
    type Error = WorkerError;

    fn execute(&self, _: ProcessRequest) -> Result<ProcessOutput, WorkerError> {
        if self.timeout {
            return Err(WorkerError::Protocol("time bound exceeded".into()));
        }
        Ok(ProcessOutput {
            exit_code: self.exit_code,
            stdout: b"{}".to_vec(),
            stderr: Vec::new(),
        })
    }
}

struct ScriptExec;
impl CommandExecutor for ScriptExec {
    fn execute(
        &mut self,
        argv: &[String],
        _: &[(String, String)],
        _: Option<&Path>,
        _: Option<&[u8]>,
        _: f64,
    ) -> PublicationResult<Vec<u8>> {
        if argv.iter().any(|a| a == "ls-remote") {
            return Ok(format!("{}\trefs/heads/feature/x\n", "a".repeat(40)).into_bytes());
        }
        if argv.iter().any(|a| a == "api") {
            return Ok(
                serde_json::to_vec(&json!([{"html_url": "https://github.com/a/b/pull/9"}]))
                    .unwrap(),
            );
        }
        Ok(Vec::new())
    }
}

struct StubClaimStore {
    renew_ok: bool,
    finishes: Arc<Mutex<Vec<(String, String)>>>,
}

impl PublicationClaimPort for StubClaimStore {
    fn publication_claim(&self, _: &str) -> Result<Option<Value>, ProviderError> {
        Ok(None)
    }
    fn publication_claim_for_branch_policy(&self, _: &str) -> Result<Option<Value>, ProviderError> {
        Ok(None)
    }
    fn review_claim(&self, _: &str) -> Result<Option<Value>, ProviderError> {
        Ok(None)
    }
    fn review_claim_for_branch_policy(&self, _: &str) -> Result<Option<Value>, ProviderError> {
        Ok(None)
    }
    fn merge_claim(&self, _: &str) -> Result<Option<Value>, ProviderError> {
        Ok(None)
    }
    fn publication_renew(&self, _: &Value) -> Result<bool, ProviderError> {
        Ok(self.renew_ok)
    }
    fn publication_finish(
        &self,
        _: &Value,
        status: &str,
        summary: &str,
        _: Option<&str>,
        _: Option<&str>,
        _: Option<&str>,
    ) -> Result<Value, ProviderError> {
        self.finishes
            .lock()
            .unwrap()
            .push((status.to_string(), summary.to_string()));
        Ok(json!({"recorded": true}))
    }
}

struct StubSnap;
impl SnapshotPort for StubSnap {
    fn create(&mut self, _: &Value) -> Result<ReviewSnapshot, ReviewError> {
        Err(ReviewError::Busy)
    }
}

struct StubChecks;
impl ChecksPort for StubChecks {
    fn quiesce(&mut self, _: &Value) -> Result<(), ReviewError> {
        Ok(())
    }
    fn run(
        &mut self,
        _: &Value,
        _: &Path,
        _: &AtomicBool,
    ) -> Result<VerificationReportData, VerificationFailure> {
        Err(VerificationFailure {
            report: Box::new(
                crate::publication::verification::VerificationReport {
                    checks_passed: false,
                    category: "stub".into(),
                    code: "stub".into(),
                    summary: "stub".into(),
                    toolchain: String::new(),
                    checks: Vec::new(),
                    findings: Vec::new(),
                    evidence_digest: "0".repeat(64),
                    cleanup_confirmed: true,
                    retry_observation: None,
                }
                .into_data(),
            ),
        })
    }
}

#[test]
fn jenkins_observer_execute_reader_clock_and_config_cover_offline_paths() {
    let exec_ok = IoClientObserverExecute::new(StubProcClient {
        exit_code: 0,
        timeout: false,
    });
    assert_eq!(
        exec_ok
            .execute(&["/usr/bin/true".into()], &[("K".into(), "V".into())], 2.0)
            .unwrap(),
        b"{}"
    );
    assert!(exec_ok.execute(&[], &[], 1.0).is_err());

    let exec_fail = IoClientObserverExecute::new(StubProcClient {
        exit_code: 1,
        timeout: false,
    });
    assert!(exec_fail
        .execute(&["/usr/bin/false".into()], &[], 1.0)
        .is_err());

    let exec_to = IoClientObserverExecute::new(StubProcClient {
        exit_code: 0,
        timeout: true,
    });
    assert!(exec_to
        .execute(&["/usr/bin/sleep".into()], &[], 1.0)
        .is_err());

    let clock = StdMonotonicClock::default();
    assert!(clock.now() >= 0.0);

    let root = std::env::temp_dir().join(format!("fpub-obs-{}", Uuid::new_v4()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let f = root.join("input.json");
    std::fs::write(&f, b"{}").unwrap();
    assert!(ImmutableReader.read(&f, 1024).is_err());

    let cfg = JenkinsReadObserverConfig::parse(&json!({
        "version": 1,
        "binary": "/usr/local/bin/jenkins-read",
        "binary_sha256": "a".repeat(64),
        "jenkins_config": "/etc/forge/jenkins.json",
        "jenkins_config_sha256": "b".repeat(64),
        "jobs": [crate::publication::jenkins_observer::JOBS[0]],
        "page_size": 20,
        "max_pages": 10,
        "timeout_seconds": 15,
    }))
    .unwrap();
    assert_eq!(cfg.page_size, 20);
    assert!(JenkinsReadObserverConfig::parse(&json!("bad")).is_err());
    assert!(JenkinsReadObserverConfig::parse(&json!({
        "version": 1,
        "binary": "relative/bin",
        "binary_sha256": "a".repeat(64),
        "jenkins_config": "/etc/forge/jenkins.json",
        "jenkins_config_sha256": "b".repeat(64),
        "jobs": [crate::publication::jenkins_observer::JOBS[0]],
    }))
    .is_err());
    assert!(JenkinsReadObserverConfig::parse(&json!({
        "version": 1,
        "binary": "/usr/local/bin/jenkins-read",
        "binary_sha256": "short",
        "jenkins_config": "/etc/forge/jenkins.json",
        "jenkins_config_sha256": "b".repeat(64),
        "jobs": [crate::publication::jenkins_observer::JOBS[0]],
    }))
    .is_err());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn publication_worker_lease_and_process_handle_offline_failures() {
    let root = std::env::temp_dir().join(format!("fpub-wk-{}", Uuid::new_v4()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let worker_cfg = parse_worker_config(&json!({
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
    })).unwrap();
    let pub_cfg = parse_config(
        &json!({
            "worker_config": root.join("w.json"),
            "repositories": {"homelab": "fixture/project"},
            "github_config_dir": root.join("home/.config/gh"),
        }),
        &worker_cfg,
        None,
    )
    .unwrap();

    let finishes = Arc::new(Mutex::new(Vec::new()));
    let store = Arc::new(StubClaimStore {
        renew_ok: true,
        finishes,
    });
    let mut pw = PublicationWorker::new(
        pub_cfg.clone(),
        store,
        Box::new(StubSnap),
        GitRepositoryProvider::new(pub_cfg.clone(), Box::new(ScriptExec), None, None),
        Box::new(StubChecks),
        GitHubPullRequestClient::new(pub_cfg.clone(), Box::new(ScriptExec)),
        ReviewedCandidateProvider::new(
            pub_cfg.state_root().join("reviews"),
            json!(pub_cfg.checks),
            json!(pub_cfg.required_hosted_checks),
            LEGACY_PROFILE.to_string(),
            BTreeMap::new(),
            Box::new(GitRepositoryProvider::new(
                pub_cfg.clone(),
                Box::new(ScriptExec),
                None,
                None,
            )),
            None,
        ),
    );
    pw.refresh_automation();
    assert!(pw.automation.is_empty());

    assert!(pw.process(&json!({"publication_id": "not-uuid"})).is_err());

    let valid_job = json!({
        "publication_id": "66666666-6666-4666-8666-666666666666",
        "workflow_id": "11111111-1111-4111-8111-111111111111",
        "task_id": "55555555-5555-4555-8555-555555555555",
        "correlation_id": "22222222-2222-4222-8222-222222222222",
        "owner_id": "fixture-owner",
        "project_alias": "homelab",
        "source_mode": "branch",
        "workspace_digest": "a".repeat(64),
        "branch_publication_id": "66666666-6666-4666-8666-666666666666",
    });
    assert!(pw.process(&valid_job).is_err());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn native_ci_proofs_postfix_and_candidate_validation_cover_offline_paths() {
    let root = std::env::temp_dir().join(format!("fpub-pf-{}", Uuid::new_v4()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();

    assert!(NativePostfixProofConfig::new(
        PathBuf::from("rel"),
        root.clone(),
        effective_uid(),
        root.clone()
    )
    .is_err());
    assert!(NativePostfixProofConfig::new(
        root.join("../x"),
        root.clone(),
        effective_uid(),
        root.clone()
    )
    .is_err());
    let cfg = NativePostfixProofConfig::new(
        root.join("pub.json"),
        root.join("state"),
        effective_uid(),
        root.join("root-res"),
    )
    .unwrap();
    let proof = NativePostfixProof::new(cfg.clone(), ActivePublicationSelector::default());
    let cmd = NativeCiPostfix::new(
        "homelab".into(),
        Uuid::parse_str("55555555-5555-4555-8555-555555555555").unwrap(),
        1,
        Uuid::parse_str("77777777-7777-4777-8777-777777777777").unwrap(),
        Uuid::parse_str("99999999-9999-4999-8999-999999999999").unwrap(),
        Uuid::parse_str("12121212-1212-4121-8121-121212121212").unwrap(),
        "a".repeat(40),
        "f".repeat(64),
        "idem-1".into(),
        "note".into(),
    )
    .unwrap();
    let task = json!({"id": "55555555-5555-4555-8555-555555555555", "owner_id": "fixture", "project_alias": "homelab", "latest_attempt_id": "88888888-8888-4888-8888-888888888888", "correlation_id": "22222222-2222-4222-8222-222222222222"});
    let review = json!({"review_id": "77777777-7777-4777-8777-777777777777", "candidate_commit": "a".repeat(40), "gate_manifest_sha256": format!("sha256:{}", "b".repeat(64)), "verification": {"integration_base": "a".repeat(40)}});
    let workflow = json!({"workflow_id": "11111111-1111-4111-8111-111111111111"});

    assert!(proof.acquire(&cmd, &task, &review, &workflow).is_err());
    let idx_path = cfg
        .state_root
        .join("native-ci/reviews/77777777-7777-4777-8777-777777777777.json");
    durable_json(
        &idx_path,
        &json!({"version": "bad", "action_id": "not-uuid"}),
        0o600,
    )
    .unwrap();
    assert!(proof.acquire(&cmd, &task, &review, &workflow).is_err());

    let deliv_cfg = DeliveryConfig::parse(&json!({
        "owner": "fixture-owner",
        "worker_id": "worker-1",
        "verification_profile": LEGACY_PROFILE,
        "database": {"host": "/var/run/postgresql", "port": 5432, "name": "forge_agent", "user": "forge_coding_reconciler"},
        "projects": {"homelab": {"repository": "fixture/project", "canonical_repo": root.join("repo")}},
        "state_root": root.join("deliv-state"),
        "spool_root": root.join("spool"),
        "results_root": root.join("results"),
        "github_config_dir": root.join("gh"),
        "jenkins_binary": root.join("jenkins"),
        "jenkins_binary_sha256": "a".repeat(64),
        "jenkins_config": root.join("jenkins.json"),
        "verifier": root.join("verify"),
    })).unwrap();
    let jport = ForgeJenkinsPort::new(deliv_cfg.clone(), Box::new(ScriptExec), None);
    let mut tport = TrustedDeliveryPort::new(deliv_cfg, jport, Box::new(ScriptExec), None);
    let bad_req = json!({"action_id": "10000000-0000-4000-8000-000000000001", "workflow_id": "11111111-1111-4111-8111-111111111111", "project_alias": "homelab", "identity_protocol": "unknown-v9"});
    assert!(tport.prepare_candidate(&bad_req, &|| Ok(())).is_err());
    let miss_id_req = json!({"action_id": "10000000-0000-4000-8000-000000000001", "workflow_id": "11111111-1111-4111-8111-111111111111", "project_alias": "homelab", "identity_protocol": "content-v2"});
    assert!(tport.prepare_candidate(&miss_id_req, &|| Ok(())).is_err());
    let _ = std::fs::remove_dir_all(&root);
}
