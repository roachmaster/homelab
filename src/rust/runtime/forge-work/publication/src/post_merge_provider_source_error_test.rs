use super::*;
use crate::publication::durable_files::durable_json;
use crate::publication::publication_clients::{CommandExecutor, PublicationResult};
use crate::publication::trusted_delivery::{DeliveryConfig, ForgeJenkinsPort};
use crate::publication::trusted_delivery_provider::TrustedDeliveryPort;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

static PM_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Clone)]
struct PmState {
    remote_main: Arc<Mutex<String>>,
}

impl CommandExecutor for PmState {
    fn execute(
        &mut self,
        argv: &[String],
        _env: &[(String, String)],
        _cwd: Option<&Path>,
        _data: Option<&[u8]>,
        _timeout_seconds: f64,
    ) -> PublicationResult<Vec<u8>> {
        let head = self.remote_main.lock().unwrap().clone();
        let tree = "b".repeat(40);
        if argv.iter().any(|a| a.ends_with("git/ref/heads/main")) {
            return Ok(serde_json::to_vec(&json!({
                "ref": "refs/heads/main",
                "object": {"type": "commit", "sha": head},
            }))
            .unwrap());
        }
        if argv.iter().any(|a| a.ends_with("^{commit}")) {
            return Ok(format!("{head}\n").into_bytes());
        }
        if argv.iter().any(|a| a.ends_with("^{tree}")) {
            return Ok(format!("{tree}\n").into_bytes());
        }
        if argv.iter().any(|a| a == "merge-base") {
            return Ok(format!("{head}\n").into_bytes());
        }
        if argv.iter().any(|a| a == "ls-tree") {
            let blob = "c".repeat(40);
            return Ok(format!("100644 blob {blob}\tsrc/lib.rs\0").into_bytes());
        }
        if argv.iter().any(|a| a == "cat-file") {
            return Ok(b"pub fn ok() {}\n".to_vec());
        }
        if argv.iter().any(|a| a == "create") {
            if let Some(bundle) = argv.iter().find(|a| a.ends_with(".bundle")) {
                std::fs::write(bundle, b"bundle").unwrap();
            }
            return Ok(Vec::new());
        }
        Ok(Vec::new())
    }
}

#[test]
fn source_preparation_keeps_typed_rejection_across_the_normal_provider_boundary() {
    let source = crate::publication::trusted_delivery::SourceArtifactRejected::new(
        &"a".repeat(40),
        &"b".repeat(40),
        &"b".repeat(40),
        vec![(
            "cache/fixture.pyc".into(),
            "private_or_generated_artifact".into(),
        )],
        1,
    )
    .unwrap();
    match provider_error(DeliveryError::Artifacts(Box::new(source.clone()))) {
        ProviderError::SourceArtifacts(actual) => assert_eq!(*actual, source),
        _ => panic!("source rejection must not become a transient text error"),
    }
}

#[test]
fn post_merge_provider_prepares_replays_supersedes_verifies_and_cancels_offline() {
    let seq = PM_SEQ.fetch_add(1, Ordering::Relaxed);
    let root = std::env::temp_dir().join(format!("forge-pm-7d-{}-{seq}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let cfg_path = root.join("jenkins.json");
    durable_json(&cfg_path, &json!({"url": "http://127.0.0.1:8080"}), 0o600).unwrap();
    let bin_path = root.join("jenkins");
    std::fs::write(&bin_path, b"jenk").unwrap();
    std::fs::set_permissions(
        &bin_path,
        std::os::unix::fs::PermissionsExt::from_mode(0o600),
    )
    .unwrap();
    let commit = "a".repeat(40);
    let tree = "b".repeat(40);
    let pm_state = PmState {
        remote_main: Arc::new(Mutex::new(commit.clone())),
    };

    // Legacy profile rejected by PostMergeVerificationProvider::new
    let bad_cfg = DeliveryConfig::parse(&json!({
        "owner": "owner-1",
        "worker_id": "worker-1",
        "database": {"host": "/var/run/postgresql", "port": 5432, "name": "forge_agent", "user": "forge_coding_reconciler"},
        "projects": {"homelab": {"repository": "lrocha/homelab", "canonical_repo": root.join("repo")}},
        "state_root": root.join("state"),
        "spool_root": root.join("spool"),
        "results_root": root.join("results"),
        "github_config_dir": root.join("gh"),
        "jenkins_binary": &bin_path,
        "jenkins_binary_sha256": format!("{:x}", Sha256::digest(b"jenk")),
        "jenkins_config": &cfg_path,
        "verifier": "/etc/hosts",
        "verification_profile": crate::publication::ci_contract::LEGACY_PROFILE,
    }))
    .unwrap();
    let bad_jenk = ForgeJenkinsPort::new(bad_cfg.clone(), Box::new(pm_state.clone()), None);
    let bad_port = TrustedDeliveryPort::new(bad_cfg, bad_jenk, Box::new(pm_state.clone()), None);
    assert!(PostMergeVerificationProvider::new(bad_port).is_err());

    let cfg = DeliveryConfig::parse(&json!({
        "owner": "owner-1",
        "worker_id": "worker-1",
        "database": {"host": "/var/run/postgresql", "port": 5432, "name": "forge_agent", "user": "forge_coding_reconciler"},
        "projects": {"homelab": {"repository": "lrocha/homelab", "canonical_repo": root.join("repo")}},
        "state_root": root.join("state"),
        "spool_root": root.join("spool"),
        "results_root": root.join("results"),
        "github_config_dir": root.join("gh"),
        "jenkins_binary": &bin_path,
        "jenkins_binary_sha256": format!("{:x}", Sha256::digest(b"jenk")),
        "jenkins_config": &cfg_path,
        "verifier": "/etc/hosts",
        "verification_profile": SCOPED_PROFILE,
    }))
    .unwrap();
    let jenk = ForgeJenkinsPort::new(cfg.clone(), Box::new(pm_state.clone()), None);
    let port = TrustedDeliveryPort::new(cfg, jenk, Box::new(pm_state.clone()), None);
    let mut provider = PostMergeVerificationProvider::new(port).unwrap();

    let job = json!({
        "post_merge_id": "11111111-1111-4111-8111-111111111111",
        "owner_id": "owner-1",
        "project_alias": "homelab",
        "workflow_id": "22222222-2222-4222-8222-222222222222",
        "merge_commit": commit,
        "merge_tree": tree,
        "correlation_id": "33333333-3333-4333-8333-333333333333",
        "verification_attempt_id": "44444444-4444-4444-8444-444444444444",
    });
    let lease_ok = || -> PublicationResult<()> { Ok(()) };

    // First prepare writes durable post-merge-binding.json.
    let prepared = provider.prepare(&job, &lease_ok).unwrap();
    assert_eq!(prepared["status"], "prepared");
    let req = prepared["request"].clone();

    // Second prepare replays binding from disk cleanly.
    let replayed = provider.prepare(&job, &lease_ok).unwrap();
    assert_eq!(replayed["status"], "prepared");

    // Verify & cancel check request against binding before delegating.
    let mut wrong_req = req.clone();
    wrong_req["gate_manifest_sha256"] = json!("wrong");
    assert!(provider.verify(&job, &wrong_req, &lease_ok).is_err());
    let _ = provider.verify(&job, &req, &lease_ok);
    let _ = provider.cancel(&job, &req, &lease_ok);

    // Scope denied checks + superseded branch when main advances.
    let mut bad_owner = job.clone();
    bad_owner["owner_id"] = json!("other");
    assert!(provider.prepare(&bad_owner, &lease_ok).is_err());
    *pm_state.remote_main.lock().unwrap() = "d".repeat(40);
    let sup = provider.prepare(&job, &lease_ok).unwrap();
    assert_eq!(sup["status"], "superseded");

    let _ = std::fs::remove_dir_all(&root);
}
