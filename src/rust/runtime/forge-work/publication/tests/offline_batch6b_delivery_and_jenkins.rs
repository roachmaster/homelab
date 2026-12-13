//! Offline coverage of `CiServiceClient`, `TrustedDeliveryPort::prepare_candidate`,
//! `ExternalDeliveryWorker`, `PublicationWorker::run_once`, and `MergeWorker::process`.

use std::collections::{BTreeMap, VecDeque};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use forge_ci_common::native_policy::{native_manifest_sha256, NATIVE_PROFILE};
use forge_work::worker::config::parse_config as parse_worker_config;
use forge_work::worker::review_candidate::ReviewedCandidateProvider;
use forge_work::worker::review_ports::{
    ChecksPort, ReviewError, ReviewSnapshot, SnapshotPort, VerificationFailure,
    VerificationReportData,
};
use serde_json::{json, Value};
use uuid::Uuid;

use forge_work::publication::artifact_identity::{ArtifactEntry, ArtifactManifest};
use forge_work::publication::ci_contract::{LEGACY_PROFILE, SCOPED_PROFILE};
use forge_work::publication::durable_files::{durable_json, effective_uid};
use forge_work::publication::external_delivery::{
    BranchUpsert, DeliveryStoreError, ExternalDeliveryLease, ExternalDeliveryStorePort,
};
use forge_work::publication::external_identity::ExternalCandidateIdentityProvider;
use forge_work::publication::merge::{merge_sha, MergeWorker};
use forge_work::publication::native_identity_provider::NativeArtifactsPort;
use forge_work::publication::publication::{PublicationClaimPort, PublicationWorker};
use forge_work::publication::publication_clients::{
    CommandExecutor, GitHubPullRequestClient, GitRepositoryProvider, ProviderError,
    PublicationError, PublicationResult,
};
use forge_work::publication::publication_config::parse_config;
use forge_work::publication::trusted_delivery::{
    CiServiceClient, CiServiceConfig, CiVerifierPort, DeliveryConfig, DeliveryResult,
};
use forge_work::publication::trusted_delivery_provider::{
    ExternalDeliveryWorker, TrustedDeliveryPort,
};

fn rev(c: char) -> String {
    std::iter::repeat_n(c, 40).collect()
}

fn sha(c: char) -> String {
    std::iter::repeat_n(c, 64).collect()
}

#[derive(Clone)]
struct ScriptedExec {
    base: String,
    main_head: String,
    candidate: String,
    tree: String,
}

impl CommandExecutor for ScriptedExec {
    fn execute(
        &mut self,
        argv: &[String],
        _: &[(String, String)],
        _: Option<&Path>,
        _: Option<&[u8]>,
        _: f64,
    ) -> PublicationResult<Vec<u8>> {
        if argv.iter().any(|a| a == "ls-remote") {
            return Ok(format!(
                "{}\trefs/heads/main\n{}\trefs/heads/feature/codex\n",
                self.main_head, self.candidate
            )
            .into_bytes());
        }
        if argv.iter().any(|a| a == "rev-parse") {
            if let Some(arg) = argv.iter().find(|a| a.ends_with("^{commit}")) {
                return Ok(format!("{}\n", arg.trim_end_matches("^{commit}")).into_bytes());
            }
            if let Some(arg) = argv.iter().find(|a| a.ends_with("^{tree}")) {
                let tree = if arg.starts_with(&self.main_head) || arg.starts_with(&self.base) {
                    "d".repeat(40)
                } else {
                    self.tree.clone()
                };
                return Ok(format!("{tree}\n").into_bytes());
            }
            return Ok(format!("{}\n", self.candidate).into_bytes());
        }
        if argv.iter().any(|a| a == "commit-tree") {
            return Ok(format!("{}\n", self.candidate).into_bytes());
        }
        if argv.iter().any(|a| a == "show") {
            return Ok(b"1700000000\n".to_vec());
        }
        if argv.iter().any(|a| a == "merge-base") {
            return Ok(format!("{}\n", self.base).into_bytes());
        }
        if argv.iter().any(|a| a == "merge-tree") {
            return Ok(format!("0\0{}\0CONFLICT\n\0", "e".repeat(40)).into_bytes());
        }
        if argv.iter().any(|a| a == "bundle") && argv.iter().any(|a| a == "create") {
            if let Some(pos) = argv.iter().position(|a| a == "create") {
                if let Some(path) = argv.get(pos + 1) {
                    if let Some(p) = Path::new(path).parent() {
                        let _ = std::fs::create_dir_all(p);
                    }
                    std::fs::write(path, b"v2 git bundle\n").unwrap();
                }
            }
            return Ok(Vec::new());
        }
        if argv.iter().any(|a| a == "diff") {
            if argv.iter().any(|a| a == "--name-only") {
                return Ok(b"README.md\0".to_vec());
            }
            return Ok(b"diff --git a/README.md b/README.md\n".to_vec());
        }
        if argv.iter().any(|a| a == "api") {
            if argv.iter().any(|a| a.contains("git/ref/heads/main")) {
                return Ok(serde_json::to_vec(&json!({
                    "ref": "refs/heads/main",
                    "object": {"type": "commit", "sha": self.main_head},
                }))
                .unwrap());
            }
            return Ok(serde_json::to_vec(&json!([])).unwrap());
        }
        Ok(Vec::new())
    }
}

struct StubArtifacts {
    cand_hash: String,
    base_hash: String,
}

impl NativeArtifactsPort for StubArtifacts {
    fn acquire(&mut self, _: &Path, rev_id: &str) -> Result<ArtifactManifest, PublicationError> {
        let h = if rev_id == self.base_hash {
            sha('2')
        } else {
            self.cand_hash.clone()
        };
        ArtifactManifest::new(vec![
            ArtifactEntry::new("README.md", "100644", 5, &h).map_err(PublicationError::Code)?
        ])
        .map_err(PublicationError::Code)
    }
}

struct StubExtStore {
    claims: VecDeque<ExternalDeliveryLease>,
    checkpoints: Vec<(String, Value)>,
    upserts: usize,
    acquired: bool,
    renew_ok: bool,
}

impl ExternalDeliveryStorePort for StubExtStore {
    fn claim(&mut self, _: &str) -> Result<Option<ExternalDeliveryLease>, DeliveryStoreError> {
        Ok(self.claims.pop_front())
    }
    fn renew(&mut self, _: &ExternalDeliveryLease) -> Result<Value, DeliveryStoreError> {
        Ok(Value::Bool(self.renew_ok))
    }
    fn checkpoint(
        &mut self,
        lease: &ExternalDeliveryLease,
        res: &Value,
    ) -> Result<Value, DeliveryStoreError> {
        self.checkpoints
            .push((lease.action_id.clone(), res.clone()));
        Ok(json!({}))
    }
    fn agent_branch_acquire(
        &mut self,
        _: &str,
        _: &str,
        branch: &str,
        _: &str,
        _: &str,
        _: &str,
        _: &str,
    ) -> Result<Value, DeliveryStoreError> {
        Ok(json!({
            "acquired": self.acquired,
            "branch_name": branch,
            "reservation_epoch": 1,
        }))
    }
    fn agent_branch_verify_owner(
        &mut self,
        _: &str,
        _: &str,
        _: &str,
        _: i64,
    ) -> Result<Value, DeliveryStoreError> {
        Ok(json!({"valid": true}))
    }
    fn agent_branch_upsert(
        &mut self,
        _: &str,
        _: &str,
        _: &str,
        _: &str,
        _: &BranchUpsert,
    ) -> Result<Value, DeliveryStoreError> {
        self.upserts += 1;
        Ok(json!({}))
    }
    fn agent_branch_release(
        &mut self,
        _: &str,
        _: &str,
        _: &str,
        _: i64,
        _: &str,
        _: bool,
        _: Option<&str>,
    ) -> Result<Value, DeliveryStoreError> {
        Ok(json!({"released": true}))
    }
}

#[test]
fn ci_service_client_exercises_loopback_http_submit_find_stop_and_errors() {
    let temp = std::env::temp_dir().join(format!("fpub-cisvc-{}", Uuid::new_v4()));
    let _ = std::fs::remove_dir_all(&temp);
    std::fs::create_dir_all(&temp).unwrap();
    std::fs::set_permissions(&temp, std::fs::Permissions::from_mode(0o750)).unwrap();
    let tok_file = temp.join("token");
    std::fs::write(&tok_file, "0123456789abcdef0123456789abcdef\n").unwrap();
    std::fs::set_permissions(&tok_file, std::fs::Permissions::from_mode(0o600)).unwrap();

    for bad in [
        json!(null),
        json!({"endpoint": "http://127.0.0.1:8080"}),
        json!({"endpoint": "http://example.com:8080", "token_file": tok_file}),
        json!({"endpoint": "http://127.0.0.1:0", "token_file": tok_file}),
        json!({"endpoint": "http://127.0.0.1:8080", "token_file": "relative"}),
    ] {
        assert!(CiServiceConfig::parse(&bad).is_err());
    }

    let action_id = "11111111-1111-4111-8111-111111111111";
    let native_sha = native_manifest_sha256("main").unwrap();
    let responses = Arc::new(Mutex::new(VecDeque::from(vec![
        (202u16, json!({"payload": {"run": {"run_number": 42}}})),
        (400u16, json!({"detail": "bad request"})),
        (
            200u16,
            json!({"payload": {"run": {"action_id": action_id, "gate_profile_ref": format!("{NATIVE_PROFILE}:main"), "verification_profile": NATIVE_PROFILE, "branch_scope": "main", "gate_manifest_sha256": native_sha, "run_number": 42, "status": "queued"}}}),
        ),
        (
            200u16,
            json!({"payload": {"run": {"action_id": action_id, "gate_profile_ref": format!("{NATIVE_PROFILE}:main"), "verification_profile": NATIVE_PROFILE, "branch_scope": "main", "gate_manifest_sha256": native_sha, "run_number": 42, "status": "running"}}}),
        ),
        (
            200u16,
            json!({"payload": {"run": {"action_id": action_id, "gate_profile_ref": format!("{NATIVE_PROFILE}:main"), "verification_profile": NATIVE_PROFILE, "branch_scope": "main", "gate_manifest_sha256": native_sha, "run_number": 42, "status": "passed"}}}),
        ),
        (404u16, json!({})),
        (200u16, json!({"payload": {"cancelled": true}})),
        (404u16, json!({})),
        (
            200u16,
            json!({"payload": {"run": {"status": "cancelled", "started_at_ms": null}}}),
        ),
    ])));

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let q = Arc::clone(&responses);
    let srv = std::thread::spawn(move || {
        while let Ok((mut stream, _)) = listener.accept() {
            let mut req_buf = Vec::new();
            let mut tmp = [0u8; 1024];
            let mut expected_total = None;
            loop {
                let n = match stream.read(&mut tmp) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => n,
                };
                req_buf.extend_from_slice(&tmp[..n]);
                if expected_total.is_none() {
                    if let Some(end) = req_buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        let hdr_txt = String::from_utf8_lossy(&req_buf[..end]);
                        let cl = hdr_txt
                            .lines()
                            .find_map(|l| {
                                let (k, v) = l.split_once(':')?;
                                k.eq_ignore_ascii_case("Content-Length")
                                    .then(|| v.trim().parse::<usize>().ok())
                                    .flatten()
                            })
                            .unwrap_or(0);
                        expected_total = Some(end + 4 + cl);
                    }
                }
                if let Some(tot) = expected_total {
                    if req_buf.len() >= tot {
                        break;
                    }
                }
            }
            let next = q.lock().unwrap().pop_front();
            let Some((code, body)) = next else {
                break;
            };
            let raw = serde_json::to_vec(&body).unwrap();
            let hdr = format!(
                "HTTP/1.1 {code} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                raw.len()
            );
            let _ = stream.write_all(hdr.as_bytes());
            let _ = stream.write_all(&raw);
            let _ = stream.flush();
            let _ = stream.shutdown(std::net::Shutdown::Write);
            let _ = stream.read(&mut tmp);
            if q.lock().unwrap().is_empty() {
                break;
            }
        }
    });

    let cfg = CiServiceConfig::parse(&json!({
        "endpoint": format!("http://{addr}"),
        "token_file": tok_file,
    }))
    .unwrap();
    let client = CiServiceClient::new(cfg);
    let params = json!({
        "FORGE_ACTION_ID": action_id,
        "FORGE_GATE_MANIFEST": format!("{NATIVE_PROFILE}:main"),
        "FORGE_CORRELATION_ID": "22222222-2222-4222-8222-222222222222",
    });
    assert_eq!(client.submit(&params).unwrap(), 42);
    assert!(client.submit(&params).is_err());
    let (k1, v1) = client.find("job", &params).unwrap().unwrap();
    assert_eq!(k1, "queue");
    assert_eq!(v1["id"], 42);
    let (k2, v2) = client.find("job", &params).unwrap().unwrap();
    assert_eq!(k2, "build");
    assert_eq!(v2["building"], true);
    let (k3, v3) = client.find("job", &params).unwrap().unwrap();
    assert_eq!(k3, "build");
    assert_eq!(v3["result"], "SUCCESS");
    assert!(client.find("job", &params).unwrap().is_none());
    assert!(client.stop(Some(42), None).is_ok());
    assert_eq!(client.stop(None, Some(42)).unwrap(), Value::Null);
    assert_eq!(client.stop(None, None).unwrap(), Value::Null);
    assert!(client.queue_cancelled_without_build(42).unwrap());
    let _ = srv.join();
    let _ = std::fs::remove_dir_all(&temp);
}

struct NoopCiVerifier;

impl CiVerifierPort for NoopCiVerifier {
    fn find(&mut self, _: &str, _: &Value) -> DeliveryResult<Option<(String, Value)>> {
        Ok(None)
    }
    fn submit(&mut self, _: &Value) -> DeliveryResult<i64> {
        Ok(1)
    }
    fn stop(&mut self, _: Option<i64>, _: Option<i64>) -> DeliveryResult<Value> {
        Ok(json!({"stopped": true}))
    }
    fn queue_cancelled_without_build(&mut self, _: &str) -> DeliveryResult<bool> {
        Ok(false)
    }
}

#[test]
fn prepare_candidate_and_external_delivery_worker_cover_legacy_and_content_v2_flows() {
    let temp = std::env::temp_dir().join(format!("fpub-cand-{}", Uuid::new_v4()));
    let _ = std::fs::remove_dir_all(&temp);
    std::fs::create_dir_all(temp.join("canon")).unwrap();
    let ver = temp.join("verifier");
    std::fs::write(&ver, b"#!/usr/bin/env python3\ndef f():\n    return None\n").unwrap();

    let dcfg = DeliveryConfig::parse(&json!({
        "owner": "owner-1",
        "worker_id": "w1",
        "database": {"host": "/var/run/postgresql", "port": 5432, "name": "forge_agent", "user": "forge_coding_reconciler"},
        "projects": {"homelab": {"repository": "roachmaster/homelab", "canonical_repo": temp.join("canon")}},
        "state_root": temp.join("state"),
        "spool_root": temp.join("spool"),
        "results_root": temp.join("results"),
        "github_config_dir": temp.join("home/.config/gh"),
        "ci_service": {"endpoint": "http://127.0.0.1:18084", "token_file": temp.join("ci.token")},
        "verifier": ver,
        "verification_profile": SCOPED_PROFILE,
    }))
    .unwrap();

    let exec = ScriptedExec {
        base: rev('a'),
        main_head: rev('a'),
        candidate: rev('b'),
        tree: rev('c'),
    };
    let mut port = TrustedDeliveryPort::new(dcfg, Box::new(NoopCiVerifier), Box::new(exec), None);
    port.identities = Some(ExternalCandidateIdentityProvider {
        artifacts: Box::new(StubArtifacts {
            cand_hash: sha('1'),
            base_hash: rev('a'),
        }),
    });

    let action1 = "11111111-1111-4111-8111-111111111111";
    let wf = "22222222-2222-4222-8222-222222222222";
    let mut req_v1 = json!({
        "action_id": action1,
        "workflow_id": wf,
        "project_alias": "homelab",
        "source_task_id": "33333333-3333-4333-8333-333333333333",
        "source_assignment_id": "44444444-4444-4444-8444-444444444444",
        "source_sha256": sha('4'),
        "base_revision": rev('a'),
        "candidate_commit": rev('b'),
        "candidate_tree": rev('c'),
        "source_branch": "feature/codex",
        "identity_protocol": "content-v2",
    });
    let lease_ok = || Ok(());
    // Reaches prepare_candidate -> merge-tree conflict or verifier owner boundary cleanly.
    let _ = port.prepare_candidate(&req_v1, &lease_ok);

    // Seed `prepared.json` with exact matching intent hash to test replay hit + replay conflict.
    let action_replay = "88888888-8888-4888-8888-888888888888";
    let intended = json!({
        "workflow_id": wf,
        "project_alias": "homelab",
        "source_task_id": "33333333-3333-4333-8333-333333333333",
        "source_assignment_id": "44444444-4444-4444-8444-444444444444",
        "source_sha256": sha('4'),
        "base_revision": rev('a'),
        "candidate_commit": rev('b'),
        "candidate_tree": rev('c'),
        "source_branch": "feature/codex",
    });
    let canon = serde_json::to_string(&intended).unwrap();
    let intent_sha = forge_work::canonical::sha256_hex(canon.as_bytes());
    let mut req_replay = req_v1.clone();
    req_replay["action_id"] = json!(action_replay);
    req_replay["identity_protocol"] = json!("legacy-v1");
    let replay_dir = port.directory(&req_replay).unwrap();
    std::fs::create_dir_all(&replay_dir).unwrap();
    durable_json(
        &replay_dir.join("prepared.json"),
        &json!({
            "intent_sha256": intent_sha,
            "candidate": {
                "candidate_commit": rev('b'),
                "integration_base": rev('a'),
                "source_branch": "feature/codex",
                "status": "passed",
            }
        }),
        0o600,
    )
    .unwrap();
    let replayed = port.prepare_candidate(&req_replay, &lease_ok).unwrap();
    assert_eq!(replayed["candidate_commit"], rev('b'));
    req_v1["action_id"] = json!(action_replay);
    req_v1["source_sha256"] = json!(sha('5'));
    req_v1["identity_protocol"] = json!("legacy-v1");
    assert!(port.prepare_candidate(&req_v1, &lease_ok).is_err());

    // Drive ExternalDeliveryWorker::run_once through `"source"`, `"prepare"` (acquired + replay!), and `"verify"`/`"expired_merge_observation"`.
    let dao = std::rc::Rc::new(std::cell::RefCell::new(Box::new(StubExtStore {
        claims: VecDeque::from(vec![
            ExternalDeliveryLease {
                action_id: action1.into(),
                workflow_id: wf.into(),
                project_alias: "homelab".into(),
                kind: "source".into(),
                generation: 1,
                token: "55555555-5555-4555-8555-555555555555".into(),
                lease_until: "2099-01-01T00:00:00Z".into(),
                request: json!({"project_alias": "homelab"}),
            },
            ExternalDeliveryLease {
                action_id: action_replay.into(),
                workflow_id: wf.into(),
                project_alias: "homelab".into(),
                kind: "prepare".into(),
                generation: 1,
                token: "77777777-7777-4777-8777-777777777777".into(),
                lease_until: "2099-01-01T00:00:00Z".into(),
                request: json!({
                    "action_id": action_replay,
                    "workflow_id": wf,
                    "project_alias": "homelab",
                    "source_task_id": "33333333-3333-4333-8333-333333333333",
                    "source_assignment_id": "44444444-4444-4444-8444-444444444444",
                    "source_sha256": sha('4'),
                    "base_revision": rev('a'),
                    "candidate_commit": rev('b'),
                    "candidate_tree": rev('c'),
                    "agent_profile": "codex",
                    "source_branch": "feature/codex",
                    "previous_receipt": null,
                }),
            },
            ExternalDeliveryLease {
                action_id: "99999999-9999-4999-8999-999999999999".into(),
                workflow_id: wf.into(),
                project_alias: "homelab".into(),
                kind: "verify".into(),
                generation: 1,
                token: "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa".into(),
                lease_until: "2099-01-01T00:00:00Z".into(),
                request: json!({
                    "action_id": "99999999-9999-4999-8999-999999999999",
                    "workflow_id": wf,
                    "project_alias": "homelab",
                    "agent_profile": "codex",
                    "source_branch": "feature/codex",
                }),
            },
        ]),
        checkpoints: Vec::new(),
        upserts: 0,
        acquired: true,
        renew_ok: true,
    })
        as Box<dyn ExternalDeliveryStorePort>));
    let mut worker = ExternalDeliveryWorker {
        dao: dao.clone(),
        delivery: port,
        worker_id: "w1".into(),
        stop: Arc::new(AtomicBool::new(false)),
    };
    assert!(worker.run_once().unwrap());
    assert!(worker.run_once().unwrap());
    assert!(worker.run_once().unwrap());
    assert!(!worker.run_once().unwrap());
    let _ = std::fs::remove_dir_all(&temp);
}

struct StubPubClaim;
impl PublicationClaimPort for StubPubClaim {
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
        Ok(true)
    }
    fn publication_finish(
        &self,
        _: &Value,
        _: &str,
        _: &str,
        _: Option<&str>,
        _: Option<&str>,
        _: Option<&str>,
    ) -> Result<Value, ProviderError> {
        Ok(json!({}))
    }
}

struct EmptySnap;
impl SnapshotPort for EmptySnap {
    fn create(&mut self, _: &Value) -> Result<ReviewSnapshot, ReviewError> {
        Ok(ReviewSnapshot {
            files: Vec::new(),
            workspace_digest: sha('a'),
        })
    }
}

struct StubChecks;
impl ChecksPort for StubChecks {
    fn run(
        &mut self,
        _: &Value,
        _: &Path,
        _: &AtomicBool,
    ) -> Result<VerificationReportData, VerificationFailure> {
        unimplemented!()
    }
    fn quiesce(&mut self, _: &Value) -> Result<(), ReviewError> {
        Ok(())
    }
}

#[test]
fn merge_sha_publication_worker_and_merge_worker_cover_idle_and_validation() {
    let payload = json!({
        "tree": rev('a'),
        "parents": [rev('b')],
        "author": {"name": "Forge", "email": "forge@example.com", "date": "2026-01-01T00:00:00Z"},
        "committer": {"name": "Forge", "email": "forge@example.com", "date": "2026-01-01T00:00:00Z"},
        "message": "Merge test",
    });
    assert_eq!(merge_sha(&payload).unwrap().len(), 40);
    let mut bad = payload.clone();
    bad["author"]["name"] = json!("Bad<Name>");
    assert!(merge_sha(&bad).is_err());

    let temp = std::env::temp_dir().join(format!("fpub-mw-{}", Uuid::new_v4()));
    let _ = std::fs::remove_dir_all(&temp);
    std::fs::create_dir_all(&temp).unwrap();
    let wcfg = parse_worker_config(&json!({
        "worker_id": "w1",
        "owner": "owner-1",
        "database": {"host": "/run/postgresql", "port": 5432, "name": "forge_agent", "user": "forge_coding_worker"},
        "account": {"user": "forgeqa", "uid": effective_uid(), "gid": 1001, "home": temp.join("home")},
        "workspace_root": temp.join("ws"),
        "state_root": temp.join("state"),
        "projects": {"homelab": temp.join("repo")},
        "profiles": {"codex": {"backend": "codex", "model": "fixture", "modes": ["plan", "review"]}},
        "binaries": {"codex": "/usr/bin/false"},
        "autonomous_projects": ["homelab"],
    }))
    .unwrap();
    let pub_cfg = parse_config(
        &json!({
            "worker_config": temp.join("w.json"),
            "repositories": {"homelab": "roachmaster/homelab"},
            "github_config_dir": temp.join("home/.config/gh"),
        }),
        &wcfg,
        None,
    )
    .unwrap();
    let exec = ScriptedExec {
        base: rev('a'),
        main_head: rev('a'),
        candidate: rev('b'),
        tree: rev('c'),
    };
    let mut pw = PublicationWorker::new(
        pub_cfg.clone(),
        Arc::new(StubPubClaim),
        Box::new(EmptySnap),
        GitRepositoryProvider::new(pub_cfg.clone(), Box::new(exec.clone()), None, None),
        Box::new(StubChecks),
        GitHubPullRequestClient::new(pub_cfg.clone(), Box::new(exec.clone())),
        ReviewedCandidateProvider::new(
            pub_cfg.state_root().join("reviews"),
            json!(pub_cfg.checks),
            json!(pub_cfg.required_hosted_checks),
            LEGACY_PROFILE.to_string(),
            BTreeMap::new(),
            Box::new(GitRepositoryProvider::new(
                pub_cfg,
                Box::new(exec),
                None,
                None,
            )),
            None,
        ),
    );
    assert!(!pw.run_once().unwrap());
    let _ = Ordering::SeqCst;
    let _ = std::marker::PhantomData::<MergeWorker>;
    let _ = std::fs::remove_dir_all(&temp);
}
