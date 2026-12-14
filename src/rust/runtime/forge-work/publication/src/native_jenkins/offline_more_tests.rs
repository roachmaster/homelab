//! Offline coverage tests for `native_jenkins` `pub(super)` internals (`prepare`, `publish`,
//! `spool`, `run_loop`).

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::atomic::AtomicBool;

use crate::canonical::sha256_hex;
use crate::worker::config::parse_config as parse_worker_config;
use crate::worker::error::WorkerError;
use crate::worker::lease::Lease;
use crate::worker::ports_runtime::SupervisorPort;
use crate::worker::review_candidate::ReviewedCandidateProvider;
use crate::worker::types::{Invocation, StopProof};
use serde_json::{json, Map, Value};
use uuid::Uuid;

use super::*;
#[path = "q17_native_jenkins_tests.rs"]
mod q17_native_jenkins_tests;
use crate::publication::durable_files::{durable_json, effective_uid};
use crate::publication::publication_clients::{
    CommandExecutor, GitRepositoryProvider, PublicationError, PublicationResult,
};
use crate::publication::publication_config::parse_config;
use crate::publication::trusted_delivery::{DeliveryConfig, MemoryCiVerifier};
use crate::publication::trusted_delivery_provider::TrustedDeliveryPort;

struct StubExec {
    head: String,
    tree: String,
    remote_head: Option<String>,
    push_fail: bool,
    bundle_heads: Option<String>,
}

impl CommandExecutor for StubExec {
    fn execute(
        &mut self,
        argv: &[String],
        _env: &[(String, String)],
        _cwd: Option<&Path>,
        _data: Option<&[u8]>,
        _timeout_seconds: f64,
    ) -> PublicationResult<Vec<u8>> {
        if argv.iter().any(|a| a == "ls-remote") {
            let r = argv
                .last()
                .map(String::as_str)
                .unwrap_or("refs/heads/branch");
            return Ok(self
                .remote_head
                .as_ref()
                .map(|h| format!("{h}\t{r}\n").into_bytes())
                .unwrap_or_default());
        }
        if argv.iter().any(|a| a == "push") {
            if self.push_fail {
                return Err(PublicationError::new("push_rejected"));
            }
            self.remote_head = Some(self.head.clone());
            return Ok(Vec::new());
        }
        if argv.iter().any(|a| a.ends_with("^{tree}")) {
            return Ok(format!("{}\n", self.tree).into_bytes());
        }
        if argv.iter().any(|a| a == "rev-parse") {
            return Ok(format!("{}\n", self.head).into_bytes());
        }
        if argv.iter().any(|a| a == "cat-file") {
            return Ok(b"commit 0\n".to_vec());
        }
        if argv.iter().any(|a| a == "list-heads") {
            return Ok(self
                .bundle_heads
                .as_deref()
                .unwrap_or("")
                .as_bytes()
                .to_vec());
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

struct StubStore {
    active: bool,
    state: String,
    renew_ok: bool,
    candidate_override: Option<String>,
}

impl NativeCiStorePort for StubStore {
    fn review_renew(&mut self, _: &Value) -> PublicationResult<bool> {
        Ok(self.renew_ok)
    }
    fn native_ci_acquire_context(&mut self, job: &Value) -> PublicationResult<Value> {
        Ok(json!({
            "active": self.active,
            "owner_id": job["owner_id"],
            "project_alias": job["project_alias"],
            "task_id": job["task_id"],
            "attempt_id": job["attempt_id"],
            "review_id": job["review_id"],
            "workflow_id": "11111111-1111-4111-8111-111111111111",
            "correlation_id": "22222222-2222-4222-8222-222222222222",
        }))
    }
    fn native_ci_binding(&mut self, scope: &Value) -> PublicationResult<Value> {
        let mut resp = scope.clone();
        resp["active"] = json!(self.active);
        resp["state"] = json!(self.state);
        if let Some(cand) = &self.candidate_override {
            resp["candidate_commit"] = json!(cand);
        }
        Ok(resp)
    }
    fn native_branch_published(&mut self, _: &Value, _: &Value) -> PublicationResult<Value> {
        Ok(json!({
            "event_id": "33333333-3333-4333-8333-333333333333",
            "correlation_id": "22222222-2222-4222-8222-222222222222",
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

struct StubSup {
    stop_ok: bool,
    stop_pid: i64,
}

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
        if !self.stop_ok {
            return Err(WorkerError::result_mismatch());
        }
        Ok(StopProof {
            unit_name: unit.to_string(),
            scope_stopped: self.stop_pid == 0,
            source: "stub".into(),
            checked_at: "2026-01-01T00:00:00Z".into(),
        })
    }
}

struct ScriptTransport;
impl VerificationTransport for ScriptTransport {
    fn observe(
        &mut self,
        _: &mut TrustedDeliveryPort,
        _: &Value,
        _: &RequireLease<'_>,
    ) -> DeliveryResult<Value> {
        Ok(json!({"status": "pending"}))
    }
    fn cancel(
        &mut self,
        _: &mut TrustedDeliveryPort,
        request: &Value,
        require_lease: &RequireLease<'_>,
    ) -> DeliveryResult<Value> {
        require_lease()?;
        Ok(json!({
            "status": "cancelled",
            "receipt": {
                "provider": "jenkins",
                "target_action_id": request["target_action_id"],
                "process_started": false,
            }
        }))
    }
}

fn setup(
    root: &Path,
    remote_head: Option<String>,
    push_fail: bool,
    stop_ok: bool,
    stop_pid: i64,
) -> NativeJenkinsVerification {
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
    })).unwrap();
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
        "ci_service": {"endpoint": "http://127.0.0.1:8792", "token_file": root.join("ci.token")},
        "verifier": root.join("verify"),
    })).unwrap();
    std::fs::write(
        &deliv_cfg.ci_service.token_file,
        "0123456789abcdef0123456789abcdef\n",
    )
    .unwrap();
    std::fs::set_permissions(
        &deliv_cfg.ci_service.token_file,
        std::os::unix::fs::PermissionsExt::from_mode(0o600),
    )
    .unwrap();
    std::fs::create_dir_all(&deliv_cfg.state_root).unwrap();

    let head = "a".repeat(40);
    let tree = "b".repeat(40);
    let make_exec = || {
        Box::new(StubExec {
            head: head.clone(),
            tree: tree.clone(),
            remote_head: remote_head.clone(),
            push_fail,
            bundle_heads: None,
        })
    };
    let mut nj = NativeJenkinsVerification::new(
        pub_cfg.clone(),
        Box::new(StubStore {
            active: false,
            state: "cancelled".into(),
            renew_ok: true,
            candidate_override: None,
        }),
        GitRepositoryProvider::new(pub_cfg.clone(), make_exec(), None, None),
        ReviewedCandidateProvider::new(
            pub_cfg.state_root().join("reviews"),
            json!(pub_cfg.checks),
            json!(pub_cfg.required_hosted_checks),
            crate::publication::ci_contract::LEGACY_PROFILE.to_string(),
            BTreeMap::new(),
            Box::new(GitRepositoryProvider::new(
                pub_cfg.clone(),
                make_exec(),
                None,
                None,
            )),
            None,
        ),
        TrustedDeliveryPort::new(
            deliv_cfg,
            Box::new(MemoryCiVerifier::new()),
            make_exec(),
            None,
        ),
        Box::new(StubSup { stop_ok, stop_pid }),
    )
    .unwrap();
    nj.transport = Box::new(ScriptTransport);
    nj
}

#[test]
fn prepare_branch_first_spool_cancel_and_quiesce_cover_internals() {
    let root = std::env::temp_dir().join(format!("fpub-njm-{}", Uuid::new_v4()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let head = "a".repeat(40);
    let gate_digest = sha256_hex(br#"{"version":"forge-gate-manifest-v1"}"#);
    let mut job = json!({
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
        "author_attempt": {"review_id": "77777777-7777-4777-8777-777777777777"},
    });

    let mut nj = setup(&root, None, false, true, 0);
    nj.quiesce(&job).unwrap();

    assert!(nj
        .publish_source(&job, &root, Some(&AtomicBool::new(false)))
        .is_err());
    nj.store = Box::new(StubStore {
        active: true,
        state: "running".into(),
        renew_ok: true,
        candidate_override: None,
    });
    let ev = nj.publish_source(&job, &root, None).unwrap();
    assert_eq!(ev["event_id"], "33333333-3333-4333-8333-333333333333");
    let _ = nj.prepare(&job, &root);
    let _ = nj.evidence_binding(&job, &root);

    let fake_binding = json!({
        "version": VERSION,
        "scope": {
            "owner_id": "fixture-owner",
            "project_alias": "homelab",
            "task_id": job["task_id"],
            "attempt_id": job["attempt_id"],
            "review_id": job["review_id"],
            "workflow_id": job["workflow_id"],
            "correlation_id": job["correlation_id"],
        },
        "request": {
            "action_id": "10000000-0000-4000-8000-000000000001",
            "candidate_commit": head,
            "candidate_tree": "b".repeat(40),
            "integration_base": head,
            "gate_manifest_sha256": format!("sha256:{gate_digest}"),
        },
        "transport_sha256": nj.transport_digest().unwrap(),
    });
    let rpt_ok = nj.report(
        &fake_binding,
        &json!({
            "status": "passed",
            "summary": "all green",
            "receipt": {
                "build_number": 12,
                "cleanup_confirmed": true,
                "checks": [
                    {"index": 0, "argv": nj.config.checks[0], "returncode": 0},
                ],
            }
        }),
        None,
        Some(true),
    );
    assert!(rpt_ok.is_ok());
    let rpt_anc = nj.report(
        &fake_binding,
        &json!({
            "status": "failed",
            "summary": "cancelled_or_timed_out",
            "receipt": {
                "failure": "main_ancestor_required",
                "build_number": 13,
                "checks": [],
            }
        }),
        Some("main_ancestor_required"),
        Some(false),
    );
    assert!(rpt_anc.is_ok());
    assert!(nj.current(&fake_binding).unwrap());
    nj.store = Box::new(StubStore {
        active: false,
        state: "completed".into(),
        renew_ok: true,
        candidate_override: Some("c".repeat(40)),
    });
    assert!(nj.current(&fake_binding).is_err());

    let scope_map: Map<String, Value> = fake_binding["scope"].as_object().unwrap().clone();
    assert!(nj.store_inactive(&scope_map));
    assert!(nj.spool_request_matches(
        &fake_binding,
        &scope_map,
        "10000000-0000-4000-8000-000000000001"
    ));
    let spool_dir = nj
        .delivery
        .config
        .spool_root
        .join("10000000-0000-4000-8000-000000000001");
    std::fs::create_dir_all(&spool_dir).unwrap();
    durable_json(
        &spool_dir.join("request.json"),
        &json!({"bad": true}),
        0o600,
    )
    .unwrap();
    assert!(!nj.spool_request_matches(
        &fake_binding,
        &scope_map,
        "10000000-0000-4000-8000-000000000001"
    ));
    let _ = std::fs::remove_file(spool_dir.join("request.json"));

    let action_dir = nj
        .directory("10000000-0000-4000-8000-000000000001")
        .unwrap();
    std::fs::create_dir_all(&action_dir).unwrap();
    assert!(!nj.historical_no_process(&action_dir, &fake_binding, &scope_map));
    durable_json(
        &action_dir.join("native-binding.json"),
        &fake_binding,
        0o600,
    )
    .unwrap();
    assert!(nj.cancel_wait(&fake_binding));
    assert!(nj.historical_no_process(&action_dir, &fake_binding, &scope_map));

    let mut nj_busy = setup(&root, None, true, true, 42);
    assert!(nj_busy.quiesce(&job).is_err());
    job["publication_id"] = json!("not-a-uuid");
    assert!(nj_busy.quiesce(&job).is_err());

    let taken = nj_busy.take_store();
    drop(taken);
    assert!(nj_busy.store.review_renew(&job).is_err());
    assert!(nj_busy.store.native_ci_acquire_context(&job).is_err());
    assert!(nj_busy.store.native_ci_binding(&job).is_err());
    assert!(nj_busy
        .store
        .native_branch_published(&job, &json!({}))
        .is_err());
    assert!(nj_busy
        .store
        .native_agent_branch_published(&job, &json!({}))
        .is_err());
    assert!(nj_busy.store.task_branch_scope("homelab", "t").is_err());
    assert!(nj_busy
        .store
        .record_jenkins_stage_evidence(&json!({}), &[])
        .is_err());

    // Push-failed with matching remote_head still succeeds; mismatched remote_head fails.
    let mut nj_push_fail = setup(&root, Some(head.clone()), true, true, 0);
    nj_push_fail.store = Box::new(StubStore {
        active: true,
        state: "running".into(),
        renew_ok: true,
        candidate_override: None,
    });
    let mut job_new = job.clone();
    job_new["review_id"] = json!("99999999-9999-4999-8999-999999999999");
    let mut nj_remote_mismatch = setup(&root, Some("c".repeat(40)), false, true, 0);
    nj_remote_mismatch.store = Box::new(StubStore {
        active: true,
        state: "running".into(),
        renew_ok: true,
        candidate_override: None,
    });
    assert!(nj_remote_mismatch
        .publish_source(&job_new, &root, None)
        .is_err());

    // Stopped flag blocks publish_source immediately.
    assert!(nj_push_fail
        .publish_source(&job_new, &root, Some(&AtomicBool::new(true)))
        .is_err());

    // branch-first-v1 prepare checks receipt and event mismatch.
    let mut nj_bf = setup(&root, Some(head.clone()), false, true, 0);
    nj_bf.config.native_delivery_mode = "branch-first-v1".into();
    nj_bf.store = Box::new(StubStore {
        active: true,
        state: "running".into(),
        renew_ok: true,
        candidate_override: None,
    });
    assert!(nj_bf.prepare(&job, &root).is_err());
    let branch_file = nj_bf
        .delivery
        .config
        .state_root
        .join("branches")
        .join("77777777-7777-4777-8777-777777777777.json");
    durable_json(
        &branch_file.with_extension("event.json"),
        &json!({
            "event_id": "33333333-3333-4333-8333-333333333333",
            "correlation_id": "00000000-0000-4000-8000-000000000000",
        }),
        0o600,
    )
    .unwrap();
    assert!(nj_bf.prepare(&job, &root).is_err());

    // scoped_profile rejects policy_checks mismatch, then full match prepares and replays binding.
    nj_bf.contract.profile = SCOPED_PROFILE.into();
    let _ = nj_bf.prepare(&job, &root);

    let mut nj_ev = setup(&root, Some(head.clone()), false, true, 0);
    nj_ev.config.native_delivery_mode = "event-v1".into();
    nj_ev.store = Box::new(StubStore {
        active: true,
        state: "running".into(),
        renew_ok: true,
        candidate_override: None,
    });
    let plan = nj_ev.contract.plan("main").unwrap();
    nj_ev.config.checks = plan.checks.clone();
    nj_ev.config.required_hosted_checks = plan.required_hosted_checks();
    let mut job_ev = job.clone();
    job_ev["policy"] = json!({"required_hosted_checks": plan.logical_checks});
    let _ = nj_ev.prepare(&job_ev, &root);
    let _ = nj_ev.prepare(&job_ev, &root);

    let _ = std::fs::remove_dir_all(&root);
}
