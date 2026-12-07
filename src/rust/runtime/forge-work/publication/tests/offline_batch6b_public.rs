//! Public integration offline coverage for `forge_work::publication` Batch 6B.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use forge_work::native_ci_postfix::{NativeCiPostfix, PostfixProofPort};
use forge_work::worker::config::parse_config as parse_worker_config;
use serde_json::json;
use uuid::Uuid;

use forge_work::publication::artifact_identity::{ArtifactEntry, ArtifactManifest};
use forge_work::publication::artifact_source::{
    DirectoryArtifactSource, DirectorySourceConfig, GitArtifactGitPort, GitArtifactSource,
    GitSourceConfig, SourceLimits,
};
use forge_work::publication::ci_contract::{CiGateContractFactory, LEGACY_PROFILE};
use forge_work::publication::cicd_artifacts::{
    chunk_stage_log, extract_error_excerpt, parse_test_summary,
};
use forge_work::publication::durable_files::{durable_json, effective_uid};
use forge_work::publication::external_identity::{
    ci_policy_body, validate_content_identity, ExternalCandidateIdentityProvider,
};
use forge_work::publication::native_ci_proofs::{
    ActivePublicationSelector, NativePostfixProof, NativePostfixProofConfig, OLD_HELPER,
};
use forge_work::publication::native_identity_provider::NativeArtifactsPort;
use forge_work::publication::publication::{validate_job, validate_publication_factory_config};
use forge_work::publication::publication_clients::{
    CommandExecutor, PublicationError, PublicationResult,
};
use forge_work::publication::publication_config::{
    absolute_path, default_checks, identifier, load_config, parse_config, parse_proxy,
};
use forge_work::publication::trusted_delivery::{DeliveryConfig, ForgeJenkinsPort, PARAMETERS};
use forge_work::publication::trusted_delivery_provider::{
    DeliveryProviderFactory, TrustedDeliveryPort,
};

fn sha_fill(ch: char) -> String {
    std::iter::repeat_n(ch, 64).collect()
}

fn rev_fill(ch: char) -> String {
    std::iter::repeat_n(ch, 40).collect()
}

struct StubGit {
    fail_rev_parse: bool,
    bad_tree_sha: bool,
    malformed_ls_tree: bool,
    duplicate_path: bool,
    wrong_blob_size: bool,
}

impl Default for StubGit {
    fn default() -> Self {
        Self {
            fail_rev_parse: false,
            bad_tree_sha: false,
            malformed_ls_tree: false,
            duplicate_path: false,
            wrong_blob_size: false,
        }
    }
}

impl GitArtifactGitPort for StubGit {
    fn run_git(&self, _: &Path, args: &[&str], _: f64) -> Result<Vec<u8>, String> {
        if args.contains(&"rev-parse") {
            if self.fail_rev_parse {
                return Err("rev-parse error".into());
            }
            if self.bad_tree_sha {
                return Ok(b"not-a-sha\n".to_vec());
            }
            return Ok(format!("{}\n", rev_fill('a')).into_bytes());
        }
        if args.contains(&"ls-tree") {
            if self.malformed_ls_tree {
                return Ok(b"bad-entry-without-tab\0".to_vec());
            }
            let blob_a = rev_fill('b');
            let blob_b = rev_fill('c');
            let mut out = format!("100644 blob {blob_a} 5\tREADME.md\0").into_bytes();
            let second_path = if self.duplicate_path {
                "README.md"
            } else {
                "src/lib.rs"
            };
            out.extend_from_slice(format!("100644 blob {blob_b} 8\t{second_path}\0").as_bytes());
            return Ok(out);
        }
        if args.contains(&"cat-file") {
            let blob_id = args.last().copied().unwrap_or_default();
            if blob_id == rev_fill('b') {
                return Ok(if self.wrong_blob_size {
                    b"x".to_vec()
                } else {
                    b"hello".to_vec()
                });
            }
            return Ok(b"pub fn a".to_vec());
        }
        Ok(Vec::new())
    }
}

struct StubNativeArtifacts;
impl NativeArtifactsPort for StubNativeArtifacts {
    fn acquire(&mut self, _: &Path, rev: &str) -> Result<ArtifactManifest, PublicationError> {
        let content = if rev == rev_fill('a') {
            sha_fill('1')
        } else {
            sha_fill('2')
        };
        let entries = vec![
            ArtifactEntry::new("README.md", "100644", 5, &content)
                .map_err(|e| PublicationError::Code(e))?,
            ArtifactEntry::new("src/resources/deploy/gate.sh", "100755", 10, &sha_fill('3'))
                .map_err(|e| PublicationError::Code(e))?,
        ];
        ArtifactManifest::new(entries).map_err(|e| PublicationError::Code(e))
    }
}

struct NoopExec;
impl CommandExecutor for NoopExec {
    fn execute(
        &mut self,
        _: &[String],
        _: &[(String, String)],
        _: Option<&Path>,
        _: Option<&[u8]>,
        _: f64,
    ) -> PublicationResult<Vec<u8>> {
        Ok(b"{}".to_vec())
    }
}

#[test]
fn artifact_source_git_and_directory_cover_acquisition_and_validation_errors() {
    let temp = std::env::temp_dir().join(format!("fpub-art-{}", Uuid::new_v4()));
    let _ = std::fs::remove_dir_all(&temp);
    std::fs::create_dir_all(temp.join("src")).unwrap();
    std::fs::write(temp.join("src/a.txt"), b"alpha").unwrap();

    assert!(SourceLimits::new(0, 1, 1, 1).is_err());
    let limits = SourceLimits::new(100, 1024 * 1024, 10 * 1024 * 1024, 30).unwrap();
    assert!(GitSourceConfig::new(PathBuf::from("relative"), "HEAD".into(), limits).is_err());
    assert!(GitSourceConfig::new(temp.clone(), "-flag".into(), limits).is_err());
    let gcfg = GitSourceConfig::new(temp.clone(), rev_fill('a'), limits).unwrap();

    let manifest = GitArtifactSource {
        config: gcfg.clone(),
        git: Arc::new(StubGit::default()),
    }
    .acquire()
    .unwrap();
    assert_eq!(manifest.entries.len(), 2);

    for bad in [
        StubGit {
            bad_tree_sha: true,
            ..Default::default()
        },
        StubGit {
            malformed_ls_tree: true,
            ..Default::default()
        },
        StubGit {
            duplicate_path: true,
            ..Default::default()
        },
        StubGit {
            wrong_blob_size: true,
            ..Default::default()
        },
        StubGit {
            fail_rev_parse: true,
            ..Default::default()
        },
    ] {
        assert!(GitArtifactSource {
            config: gcfg.clone(),
            git: Arc::new(bad),
        }
        .acquire()
        .is_err());
    }

    let dcfg = DirectorySourceConfig::new(temp.clone(), limits).unwrap();
    let dmanifest = DirectoryArtifactSource { config: dcfg }.acquire().unwrap();
    assert_eq!(dmanifest.entries.len(), 1);
    let _ = std::fs::remove_dir_all(&temp);
}

#[test]
fn external_identity_prepare_validate_and_error_cases() {
    let plan = CiGateContractFactory::new(LEGACY_PROFILE)
        .unwrap()
        .create()
        .plan("main")
        .unwrap();
    let mut bad_plan = plan.clone();
    bad_plan.scope = "unknown".into();
    assert!(ci_policy_body(&bad_plan, &sha_fill('a')).is_err());

    let policy = ci_policy_body(&plan, &sha_fill('a')).unwrap();
    let mut provider = ExternalCandidateIdentityProvider {
        artifacts: Box::new(StubNativeArtifacts),
    };
    let generation = Uuid::parse_str("11111111-1111-4111-8111-111111111111").unwrap();
    let (snap, reference) = provider
        .prepare(
            Path::new("/tmp"),
            &rev_fill('a'),
            &rev_fill('b'),
            &policy,
            generation,
            &|p| p.starts_with("src/resources/deploy/"),
        )
        .unwrap();
    assert!(ExternalCandidateIdentityProvider::validate_snapshot(&snap, &reference).is_ok());

    for mut bad_ref in [json!({}), json!(null)] {
        assert!(validate_content_identity(&bad_ref).is_err());
        bad_ref = reference.clone();
        bad_ref["version"] = json!(2);
        assert!(validate_content_identity(&bad_ref).is_err());
    }
    let mut tampered = snap.clone();
    tampered["version"] = json!(2);
    assert!(ExternalCandidateIdentityProvider::validate_snapshot(&tampered, &reference).is_err());
}

#[test]
fn publication_config_and_validation_cover_jenkins_events_agent_branches_and_load_config() {
    assert!(!default_checks().is_empty());
    assert!(identifier(&json!("bad/id")).is_err());
    assert!(absolute_path(&json!("relative")).is_err());
    assert!(parse_proxy(Some(&json!({}))).is_err());

    let temp = std::env::temp_dir().join(format!("fpub-cfg-{}", Uuid::new_v4()));
    let _ = std::fs::remove_dir_all(&temp);
    std::fs::create_dir_all(&temp).unwrap();
    let worker_path = temp.join("worker.json");
    let worker_raw = json!({
        "worker_id": "worker-1",
        "owner": "owner-1",
        "database": {"host": "/run/postgresql", "port": 5432, "name": "forge_agent", "user": "forge_coding_worker"},
        "account": {"user": "forgeqa", "uid": effective_uid(), "gid": 1001, "home": temp.join("home")},
        "workspace_root": temp.join("workspaces"),
        "state_root": temp.join("state"),
        "projects": {"homelab": temp.join("repo")},
        "profiles": {
            "codex": {"backend": "codex", "model": "fixture", "modes": ["plan", "review"]},
            "agy": {"backend": "codex", "model": "fixture", "modes": ["plan", "review"]}
        },
        "binaries": {"codex": "/usr/bin/false"},
        "autonomous_projects": ["homelab"],
    });
    std::fs::write(&worker_path, serde_json::to_vec(&worker_raw).unwrap()).unwrap();
    let worker_cfg = parse_worker_config(&worker_raw).unwrap();

    let plan = CiGateContractFactory::new(LEGACY_PROFILE)
        .unwrap()
        .create()
        .plan("detached")
        .unwrap();
    let pub_path = temp.join("pub.json");
    let valid_pub = json!({
        "worker_config": worker_path,
        "repositories": {"homelab": "roachmaster/homelab"},
        "github_config_dir": temp.join("home/.config/gh"),
        "hosted_provider": "jenkins",
        "checks": plan.checks,
        "required_hosted_checks": plan.required_hosted_checks(),
        "jenkins_delivery_config": temp.join("deliv.json"),
        "jenkins_events": {
            "config": temp.join("events.json"),
            "instance": "mc-jenkins",
            "database": {
                "host": temp.join("pg"),
                "port": 5432,
                "name": "forge",
                "user": "forge_pub",
                "passfile": temp.join("pgpass"),
                "proxy": {
                    "url": "http://127.0.0.1:9999/sql",
                    "token_file": temp.join("tok"),
                }
            }
        },
        "branch_policy": forge_work::worker::agent_branch::PERSISTENT_BRANCH_POLICY,
        "agent_branches": {"homelab": {"codex": "forge/codex-1", "agy": "forge/agy-1"}},
        "merge_enabled": true,
        "merge_method": "merge",
    });
    std::fs::write(&pub_path, serde_json::to_vec(&valid_pub).unwrap()).unwrap();
    parse_config(&valid_pub, &worker_cfg, None).unwrap();
    let cfg = load_config(&pub_path).unwrap();
    assert!(cfg.jenkins_events.is_some());
    assert!(validate_publication_factory_config(&cfg).is_ok());

    let mut bad_pub = valid_pub.clone();
    bad_pub["agent_branches"] = json!({"unknown_proj": {"codex": "feature/x"}});
    assert!(parse_config(&bad_pub, &worker_cfg, None).is_err());
    bad_pub["agent_branches"] = json!({"homelab": {"bad_prof": "feature/x"}});
    assert!(parse_config(&bad_pub, &worker_cfg, None).is_err());

    let job = json!({
        "publication_id": "11111111-1111-4111-8111-111111111111",
        "task_id": "22222222-2222-4222-8222-222222222222",
        "attempt_id": "33333333-3333-4333-8333-333333333333",
        "lease_token": "44444444-4444-4444-8444-444444444444",
        "review_id": "55555555-5555-4555-8555-555555555555",
        "plan_decision_id": null,
        "direct_implementation": true,
        "project_alias": "homelab",
        "base_revision": rev_fill('a'),
        "workspace_digest": sha_fill('b'),
        "status": "checking",
        "candidate_commit": rev_fill('c'),
        "gate_manifest_sha256": sha_fill('d'),
    });
    assert!(validate_job(&cfg, &job).is_ok());
    let mut bad_job = job.clone();
    bad_job["direct_implementation"] = json!(false);
    assert!(validate_job(&cfg, &bad_job).is_err());

    let _ = std::fs::remove_dir_all(&temp);
}

#[test]
fn cicd_parser_delivery_factory_and_postfix_proof_error_paths() {
    let (p, f, s, val) = parse_test_summary(
        "ignored",
        "ui-qa",
        "ui_qa",
        Some(&vec![
            json!({"name": "a", "status": "passed"}),
            json!({"group": "b", "status": "fail"}),
            json!({"id": "c", "status": "skipped"}),
            json!({"name": "d"}),
            json!(123),
        ]),
    );
    assert_eq!((p, f, s), (Some(1), Some(1), Some(1)));
    assert_eq!(val["framework"], "ui-qa");

    let log = "test foo::bar ... FAILED\ntest result: FAILED. 3 passed; 1 failed; 2 ignored; 0 measured; 0 filtered out\n";
    let (cp, cf, cs, cval) = parse_test_summary(log, "rust", "test", None);
    assert_eq!((cp, cf, cs), (Some(3), Some(1), Some(2)));
    assert_eq!(cval["framework"], "cargo-test");
    assert!(!chunk_stage_log(log).3.is_empty());
    assert!(!extract_error_excerpt("error[E0001]: boom\ndetail", true)
        .unwrap()
        .is_empty());

    // DeliveryProviderFactory validation error paths + TrustedDeliveryPort::parameters
    let temp = std::env::temp_dir().join(format!("fpub-del-{}", Uuid::new_v4()));
    let _ = std::fs::remove_dir_all(&temp);
    std::fs::create_dir_all(&temp).unwrap();
    let jcfg = temp.join("jenkins.json");
    let jbin = temp.join("jenkins-bin");
    let ver = temp.join("verifier");
    std::fs::write(&jbin, b"#!/bin/sh\n").unwrap();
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
    std::fs::write(&ver, b"#!/usr/bin/env python3\n").unwrap();
    let raw = json!({
        "owner": "owner-1",
        "worker_id": "w1",
        "database": {"host": "/var/run/postgresql", "port": 5432, "name": "forge_agent", "user": "forge_coding_reconciler"},
        "projects": {"homelab": {"repository": "roachmaster/homelab", "canonical_repo": temp.join("canon")}},
        "state_root": temp.join("state"),
        "spool_root": temp.join("spool"),
        "results_root": temp.join("results"),
        "github_config_dir": temp.join("gh"),
        "jenkins_binary": jbin,
        "jenkins_binary_sha256": sha_fill('e'),
        "jenkins_config": jcfg,
        "verifier": ver,
    });
    let mut dcfg = DeliveryConfig::parse(&raw).unwrap();
    // Binary SHA mismatch fails closed before verifier read.
    assert!(DeliveryProviderFactory {
        config: dcfg.clone(),
        observer: None,
    }
    .create(
        Box::new(NoopExec),
        Box::new(NoopExec),
        Arc::new(StubGit::default())
    )
    .is_err());

    let actual_bin = std::fs::read(&dcfg.jenkins_binary).unwrap();
    dcfg.jenkins_binary_sha256 = forge_work::canonical::sha256_hex(&actual_bin);
    let port = TrustedDeliveryPort::new(
        dcfg.clone(),
        ForgeJenkinsPort::new(dcfg, Box::new(NoopExec), None),
        Box::new(NoopExec),
        None,
    );
    let params = port
        .parameters(&json!({
            "action_id": "11111111-1111-4111-8111-111111111111",
            "workflow_id": "22222222-2222-4222-8222-222222222222",
            "candidate_commit": rev_fill('a'),
            "candidate_tree": rev_fill('b'),
            "integration_base": rev_fill('c'),
            "gate_manifest_sha256": sha_fill('d'),
            "correlation_id": "33333333-3333-4333-8333-333333333333",
        }))
        .unwrap();
    assert_eq!(params["FORGE_CANDIDATE_COMMIT"], rev_fill('a'));

    // NativePostfixProof reads seeded index & binding files, hitting binding checks.
    let pcfg = NativePostfixProofConfig::new(
        temp.join("pub.json"),
        temp.join("state"),
        effective_uid(),
        temp.join("root-res"),
    )
    .unwrap();
    let review_id = "44444444-4444-4444-8444-444444444444";
    let action_id = "55555555-5555-4555-8555-555555555555";
    durable_json(
        &temp.join(format!("state/native-ci/reviews/{review_id}.json")),
        &json!({"version": "forge-native-jenkins-v3", "action_id": action_id}),
        0o600,
    )
    .unwrap();
    durable_json(
        &temp.join(format!(
            "state/native-ci/actions/{action_id}/native-binding.json"
        )),
        &json!({"version": "wrong"}),
        0o600,
    )
    .unwrap();
    let pproof = NativePostfixProof::new(pcfg, ActivePublicationSelector::default());
    let pcmd = NativeCiPostfix::new(
        "homelab".into(),
        Uuid::parse_str("66666666-6666-4666-8666-666666666666").unwrap(),
        1,
        Uuid::parse_str(review_id).unwrap(),
        Uuid::parse_str("77777777-7777-4777-8777-777777777777").unwrap(),
        Uuid::parse_str("88888888-8888-4888-8888-888888888888").unwrap(),
        rev_fill('a'),
        OLD_HELPER.into(),
        "idem-1".into(),
        "note".into(),
    )
    .unwrap();
    assert!(pproof
        .acquire(
            &pcmd,
            &json!({"owner_id": "o", "project_alias": "homelab", "id": "t", "latest_attempt_id": "a", "correlation_id": "c"}),
            &json!({"review_id": review_id, "candidate_commit": rev_fill('a')}),
            &json!({"workflow_id": "w"}),
        )
        .is_err());

    let _ = std::fs::remove_dir_all(&temp);
}
