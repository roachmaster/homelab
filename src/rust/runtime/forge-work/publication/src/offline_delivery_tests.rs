//! Offline coverage tests for `native_jenkins` (`prepare.rs`, `publish.rs`),
//! `trusted_delivery_provider::candidate`, and `publication_config`.

use std::collections::BTreeMap;
use std::path::Path;

use crate::worker::config::parse_config as parse_worker_config;
use crate::worker::error::WorkerError;
use crate::worker::lease::Lease;
use crate::worker::ports_runtime::SupervisorPort;
use crate::worker::review_candidate::ReviewedCandidateProvider;
use crate::worker::types::{Invocation, StopProof};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::publication::ci_contract::LEGACY_PROFILE;
use crate::publication::durable_files::{durable_json, effective_uid};
use crate::publication::native_jenkins::{NativeCiStorePort, NativeJenkinsVerification};
use crate::publication::publication_clients::{
    CommandExecutor, GitRepositoryProvider, PublicationResult,
};
use crate::publication::publication_config::{load_config, parse_config};
use crate::publication::trusted_delivery::{DeliveryConfig, DeliveryError, ForgeJenkinsPort};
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
        if argv.iter().any(|a| a == "api") {
            return Ok(serde_json::to_vec(&json!({
                "ref": "refs/heads/main",
                "object": {"type": "commit", "sha": self.head},
            }))
            .unwrap());
        }
        if argv.iter().any(|a| a.ends_with("^{tree}")) {
            return Ok(format!("{}\n", self.tree).into_bytes());
        }
        if argv.iter().any(|a| a == "rev-parse") {
            return Ok(format!("{}\n", self.head).into_bytes());
        }
        Ok(Vec::new())
    }
}

struct StubCiStore;
impl NativeCiStorePort for StubCiStore {
    fn review_renew(&mut self, _: &Value) -> PublicationResult<bool> {
        Ok(true)
    }
    fn native_ci_acquire_context(&mut self, _: &Value) -> PublicationResult<Value> {
        Ok(json!({
            "active": true,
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
fn publication_config_and_native_jenkins_offline_queries_work() {
    let root = std::env::temp_dir().join(format!("forge-pub-deliv-{}", Uuid::new_v4()));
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

    let pub_json = root.join("publication.json");
    let worker_json = root.join("worker.json");
    std::fs::write(&worker_json, b"{}").unwrap();
    let cfg_doc = json!({
        "worker_config": worker_json,
        "repositories": {"homelab": "fixture/project"},
        "github_config_dir": root.join("home/.config/gh"),
    });
    std::fs::write(&pub_json, serde_json::to_vec(&cfg_doc).unwrap()).unwrap();
    let cfg = parse_config(&cfg_doc, &worker, Some(pub_json.clone())).unwrap();
    assert!(load_config(&root.join("missing.json")).is_err());

    let deliv_cfg = DeliveryConfig::parse(&json!({
        "owner": "fixture-owner",
        "worker_id": "worker-1",
        "database": {"host": "/var/run/postgresql", "port": 5432, "name": "forge_agent", "user": "forge_coding_reconciler"},
        "projects": {"homelab": {"repository": "fixture/project", "canonical_repo": root.join("repo")}},
        "state_root": root.join("delivery"),
        "spool_root": root.join("spool"),
        "results_root": root.join("results"),
        "github_config_dir": root.join("home/.config/gh"),
        "jenkins_binary": root.join("jenkins"),
        "jenkins_binary_sha256": "a".repeat(64),
        "jenkins_config": root.join("jenkins.json"),
        "verifier": root.join("verify"),
    }))
    .unwrap();

    let head = "a".repeat(40);
    let tree = "b".repeat(40);
    let action_id = "20000000-0000-4000-8000-000000000001";
    let review_id = "20000000-0000-4000-8000-000000000002";
    let task_id = "20000000-0000-4000-8000-000000000003";

    let jenkins = ForgeJenkinsPort::new(
        deliv_cfg.clone(),
        Box::new(ScriptExec {
            head: head.clone(),
            tree: tree.clone(),
        }),
        None,
    );
    let delivery = TrustedDeliveryPort::new(
        deliv_cfg.clone(),
        jenkins,
        Box::new(ScriptExec {
            head: head.clone(),
            tree: tree.clone(),
        }),
        None,
    );
    let git = GitRepositoryProvider::new(
        cfg.clone(),
        Box::new(ScriptExec {
            head: head.clone(),
            tree: tree.clone(),
        }),
        None,
        None,
    );
    let cand_git = GitRepositoryProvider::new(
        cfg.clone(),
        Box::new(ScriptExec {
            head: head.clone(),
            tree: tree.clone(),
        }),
        None,
        None,
    );
    let reviews_root = root.join("reviews");
    std::fs::create_dir_all(&reviews_root).unwrap();
    let candidates = ReviewedCandidateProvider::new(
        reviews_root.clone(),
        json!(cfg.checks),
        json!(cfg.required_hosted_checks),
        LEGACY_PROFILE.to_string(),
        BTreeMap::new(),
        Box::new(cand_git),
        None,
    );
    let mut nj = NativeJenkinsVerification::new(
        cfg,
        Box::new(StubCiStore),
        git,
        candidates,
        delivery,
        Box::new(StubSup),
    )
    .unwrap();

    // Seed native-ci review index, binding, observation, and candidate manifest
    let rev_dir = deliv_cfg.state_root.join("reviews");
    std::fs::create_dir_all(&rev_dir).unwrap();
    let act_dir = nj.directory(action_id).unwrap();
    std::fs::create_dir_all(&act_dir).unwrap();
    durable_json(
        &deliv_cfg.jenkins_config,
        &json!({"url": "http://127.0.0.1:8080"}),
        0o600,
    )
    .unwrap();
    let t_digest = nj.transport_digest().unwrap();
    let binding = json!({
        "version": nj.version,
        "transport_sha256": t_digest,
        "scope": {
            "review_id": review_id,
            "task_id": task_id,
            "workflow_id": "11111111-1111-4111-8111-111111111111",
            "project_alias": "homelab",
            "correlation_id": "22222222-2222-4222-8222-222222222222",
        },
        "request": {
            "action_id": action_id,
            "candidate_commit": head,
        }
    });
    durable_json(
        &rev_dir.join(format!("{review_id}.json")),
        &json!({"version": nj.version, "action_id": action_id}),
        0o600,
    )
    .unwrap();
    durable_json(&act_dir.join("native-binding.json"), &binding, 0o600).unwrap();
    durable_json(
        &act_dir.join("observation.json"),
        &json!({
            "status": "passed",
            "receipt": {
                "queue_id": 11,
                "build_number": 42,
                "cleanup_confirmed": true,
            }
        }),
        0o600,
    )
    .unwrap();
    let cand_rev_dir = reviews_root.join(review_id);
    std::fs::create_dir_all(&cand_rev_dir).unwrap();
    durable_json(
        &cand_rev_dir.join("review.json"),
        &json!({
            "review_id": review_id,
            "task_id": task_id,
            "candidate_commit": head,
            "native_ci": binding,
        }),
        0o600,
    )
    .unwrap();

    let job = json!({
        "project_alias": "homelab",
        "review_id": review_id,
        "task_id": task_id,
        "candidate_commit": head,
        "integration_base": tree,
    });
    let bref = nj.build_reference(&job).unwrap();
    assert_eq!(bref["build_number"], 42);
    let fctx = nj.failure_context(&job).unwrap().unwrap();
    assert_eq!(fctx["build"]["queue_id"], 11);
    let pub_job = nj.publication_job(&job).unwrap();
    assert_eq!(pub_job["review_id"], review_id);
    let _ = nj.quiesce(&job);

    // TrustedDeliveryPort::prepare_candidate rejection paths (bad protocol / missing identity provider)
    let j2 = ForgeJenkinsPort::new(
        deliv_cfg.clone(),
        Box::new(ScriptExec {
            head: head.clone(),
            tree: tree.clone(),
        }),
        None,
    );
    let mut port =
        TrustedDeliveryPort::new(deliv_cfg, j2, Box::new(ScriptExec { head, tree }), None);
    let err = port
        .prepare_candidate(
            &json!({
                "action_id": action_id,
                "workflow_id": "11111111-1111-4111-8111-111111111111",
                "project_alias": "homelab",
                "identity_protocol": "content-v2",
            }),
            &|| Ok(()),
        )
        .unwrap_err();
    assert!(matches!(err, DeliveryError::Value(_)));

    let _ = std::fs::remove_dir_all(&root);
}
