//! Offline tests for `publication_composition`, `ci_event_delivery`, `task_delivery`,
//! and `dao::workspace_jobs` (`SyncOrders` / `RepairOrders`).

use crate::boot::ci_event_delivery::compose_ci_events_with;
use crate::boot::memory::{test_pg_config, FixtureRow, ScriptedReply, ScriptedSessionProvider};
use crate::boot::publication_composition::{
    create_publication_worker_with, PublicationCompositionDeps,
};
use crate::boot::task_delivery::WorkerDelivery;
use crate::dao::workspace_jobs::{RepairOrders, SyncOrders, WorkspaceOrders};
use crate::io_client::task_notification::{DeliveryReply, TaskNotification, TaskPull};
use forge_ci_common::config::parse_jenkins_config;
use forge_core::io_client::IoClient;
use forge_core::provider::Factory;
use forge_work::event_delivery::{DeliveryError, DeliveryEvent, DeliveryKind};
use forge_work::publication::artifact_source::GitArtifactGitPort;
use forge_work::publication::jenkins_observer::JenkinsObserverError;
use forge_work::publication::publication::PublicationListenerPort;
use forge_work::publication::publication_clients::{CommandExecutor, PublicationResult};
use forge_work::publication::publication_config::{
    parse_config as parse_publication_config, JenkinsDatabaseConfig, JenkinsEventsConfig,
    PublicationConfig,
};
use forge_work::publication::trusted_delivery::JenkinsObserverPort;
use forge_work::worker::config::WorkerConfig;
use forge_work::worker::config_profile::{AccountConfig, DatabaseConfig};
use forge_work::worker::error::WorkerError;
use forge_work::worker::lease::Lease;
use forge_work::worker::ports_runtime::SupervisorPort;
use forge_work::worker::ports_store::WorkDeliveryPort;
use forge_work::worker::types::{Invocation, StopProof};
use forge_work::worker::workspace_sync::{
    Assignment, CheckoutReceipt, Conflict, JobError, JobOutcome, Repair, RepairLease,
    RepairObservation, RepairStage, RepairStop, SyncAttempt, SyncScope, WorkspaceJobResult,
    WriterMessage,
};
use serde_json::json;
use std::collections::VecDeque;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use uuid::Uuid;

struct TempDir(PathBuf);
impl TempDir {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "forge-pg-deliv-{tag}-{}-{}",
            std::process::id(),
            Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn sha40(c: char) -> String {
    std::iter::repeat(c).take(40).collect()
}

fn write_priv(path: &Path, bytes: &[u8]) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(path, bytes).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
}

struct StubExec;
impl CommandExecutor for StubExec {
    fn execute(
        &mut self,
        _argv: &[String],
        _env: &[(String, String)],
        _cwd: Option<&Path>,
        _data: Option<&[u8]>,
        _timeout_seconds: f64,
    ) -> PublicationResult<Vec<u8>> {
        Ok(Vec::new())
    }
}

struct StubGit;
impl GitArtifactGitPort for StubGit {
    fn run_git(&self, _repo: &Path, _args: &[&str], _timeout: f64) -> Result<Vec<u8>, String> {
        Ok(Vec::new())
    }
}

struct StubSupervisor;
impl SupervisorPort for StubSupervisor {
    fn enforces_coding_sandbox(&self) -> bool {
        true
    }
    fn argv(&mut self, _lease: &Lease, _inv: &Invocation) -> Result<Vec<String>, WorkerError> {
        Ok(vec!["/bin/true".into()])
    }
    fn proof(&mut self, unit: &str) -> Result<StopProof, WorkerError> {
        Ok(StopProof {
            unit_name: unit.into(),
            scope_stopped: true,
            source: "stub".into(),
            checked_at: "2026-12-05T12:00:00Z".into(),
        })
    }
    fn stop(&mut self, unit: &str) -> Result<StopProof, WorkerError> {
        self.proof(unit)
    }
}

struct StubListener;
impl PublicationListenerPort for StubListener {
    fn wait(&mut self, _seconds: f64) -> bool {
        false
    }
}

struct StubObserver;
impl JenkinsObserverPort for StubObserver {
    fn find(
        &mut self,
        _job: &str,
        _expected: &serde_json::Value,
    ) -> Result<Option<(String, serde_json::Value)>, JenkinsObserverError> {
        Ok(None)
    }
    fn assert_scope(
        &mut self,
        _job: &str,
        _endpoint: &str,
        _parameters: &[String],
    ) -> Result<(), JenkinsObserverError> {
        Ok(())
    }
}

fn worker_cfg(root: &Path) -> WorkerConfig {
    WorkerConfig {
        worker_id: "pub-worker".into(),
        owner: "leonardo".into(),
        database: DatabaseConfig {
            host: root.join("pg"),
            port: 5432,
            name: "forge_agent".into(),
            user: "forge_coding_worker".into(),
            reconciler_user: "forge_coding_reconciler".into(),
            passfile: None,
        },
        account: AccountConfig {
            user: "forge".into(),
            uid: 1000,
            gid: 1000,
            home: root.join("home"),
        },
        workspace_root: root.join("workspaces"),
        state_root: root.join("state"),
        projects: vec![("homelab".into(), root.join("repo"))],
        autonomous_projects: vec!["homelab".into()],
        profiles: Vec::new(),
        binaries: Vec::new(),
        allow_implement: false,
        usage: None,
        codex_session_ttl_seconds: 3600,
        usage_only_profiles: Vec::new(),
        external_reviews: false,
        grok_transport: "headless-v1".into(),
        resource_profile: "forge-native".into(),
        build_results_root: None,
        source_path: None,
    }
}

fn base_pub_cfg(root: &Path) -> PublicationConfig {
    let worker = worker_cfg(root);
    let raw = json!({
        "worker_config": root.join("worker.json"),
        "repositories": {"homelab": "example/homelab"},
        "github_config_dir": worker.account.home.join(".config/gh"),
    });
    parse_publication_config(&raw, &worker, None).unwrap()
}

fn valid_jenkins_cfg(
    owner: &str,
    project: &str,
    job: &str,
) -> forge_ci_common::config::JenkinsConfig {
    parse_jenkins_config(&json!({
        "owner": owner,
        "allowed_projects": [project],
        "allowed_instances": {"primary": {"origin": "http://127.0.0.1:18084"}},
        "allowed_jobs": {project: [job]},
        "consumers": [{"name": "observer", "handler": "observation", "event_kinds": ["build_completed"]}]
    }))
    .unwrap()
}

#[test]
fn publication_composition_and_ci_event_delivery_run_offline() {
    let tmp = TempDir::new("pub-compose");
    let sp = ScriptedSessionProvider::new();
    let pg = test_pg_config("leonardo");
    let deps = PublicationCompositionDeps {
        sessions: sp.session_factory(&pg),
        make_executor: Arc::new(|| Box::new(StubExec)),
        make_supervisor: Arc::new(|_| Ok(Box::new(StubSupervisor))),
        git_port: Arc::new(StubGit),
        make_listener: Arc::new(|_| Box::new(StubListener)),
    };

    // 1. GitHub mode + merge_enabled = true
    let mut cfg = base_pub_cfg(&tmp.0);
    cfg.merge_enabled = true;
    let w =
        create_publication_worker_with(&cfg, Arc::new(AtomicBool::new(false)), None, deps.clone())
            .unwrap();
    assert!(w.merger.is_some());

    // 2. compose_ci_events_with error paths + happy path
    let jenkins_cfg_path = tmp.0.join("jenkins-events.json");
    let delivery_cfg_path = tmp.0.join("jenkins-delivery.json");
    let jenkins_bin = tmp.0.join("jenkins-bin");
    write_priv(&jenkins_bin, b"abc");
    let params: Vec<serde_json::Value> = forge_work::publication::trusted_delivery::PARAMETERS
        .iter()
        .map(|s| json!(s))
        .collect();
    write_priv(
        &tmp.0.join("jenkins.json"),
        &serde_json::to_vec(&json!({
            "endpoint": "http://127.0.0.1:18084/",
            "allow_mutations": true,
            "observed_parameters": params,
        }))
        .unwrap(),
    );
    write_priv(
        &delivery_cfg_path,
        &serde_json::to_vec(&json!({
            "owner": "leonardo",
            "worker_id": "deliv-1",
            "jenkins_job": "forge-native-candidate",
            "database": {"host": "/var/run/postgresql", "port": 5432, "name": "forge_agent", "user": "forge_coding_reconciler"},
            "projects": {"homelab": {"repository": "example/homelab", "canonical_repo": tmp.0.join("repo")}},
            "state_root": tmp.0.join("deliv-state"),
            "spool_root": tmp.0.join("spool"),
            "results_root": tmp.0.join("results"),
            "github_config_dir": tmp.0.join("home/.config/gh"),
            "jenkins_binary": jenkins_bin,
            "jenkins_binary_sha256": "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
            "jenkins_config": tmp.0.join("jenkins.json"),
            "verifier": tmp.0.join("verify.py"),
        }))
        .unwrap(),
    );
    write_priv(
        &jenkins_cfg_path,
        &serde_json::to_vec(&json!({
            "owner": "leonardo",
            "allowed_projects": ["homelab"],
            "allowed_instances": {"primary": {"origin": "http://127.0.0.1:18084"}},
            "allowed_jobs": {"homelab": ["forge-native-candidate"]},
            "consumers": [{"name": "observer", "handler": "observation", "event_kinds": ["build_completed"]}]
        }))
        .unwrap(),
    );

    let mut w_jpub = worker_cfg(&tmp.0);
    w_jpub.state_root = tmp.0.join("jpub-state");
    let mut jcfg_pub = parse_publication_config(
        &json!({
            "worker_config": tmp.0.join("worker.json"),
            "repositories": {"homelab": "example/homelab"},
            "github_config_dir": w_jpub.account.home.join(".config/gh"),
            "hosted_provider": "jenkins",
            "jenkins_delivery_config": delivery_cfg_path,
            "merge_enabled": true,
            "native_delivery_mode": "branch-first-v1",
        }),
        &w_jpub,
        None,
    )
    .unwrap();
    jcfg_pub.jenkins_events = Some(JenkinsEventsConfig {
        config_path: jenkins_cfg_path.clone(),
        instance: "primary".into(),
        database: JenkinsDatabaseConfig {
            host: tmp.0.join("pg"),
            port: 5432,
            name: "forge_agent".into(),
            user: "forge_agent".into(),
            reconciler_user: "forge_coding_reconciler".into(),
            passfile: None,
            proxy: None,
        },
    });
    let saved_deliv = jcfg_pub.jenkins_delivery_config.take();
    assert!(compose_ci_events_with(
        &jcfg_pub,
        &valid_jenkins_cfg("other", "homelab", "forge-native-candidate"),
        Some(sp.session_factory(&pg)),
    )
    .is_err());
    assert!(compose_ci_events_with(
        &jcfg_pub,
        &valid_jenkins_cfg("leonardo", "homelab", "forge-native-candidate"),
        Some(sp.session_factory(&pg)),
    )
    .is_err());

    jcfg_pub.jenkins_delivery_config = saved_deliv;
    assert!(compose_ci_events_with(
        &jcfg_pub,
        &valid_jenkins_cfg("leonardo", "homelab", "other-job"),
        Some(sp.session_factory(&pg)),
    )
    .is_err());

    let selected = valid_jenkins_cfg("leonardo", "homelab", "forge-native-candidate");
    let (mut emitter, lookup, instance, _drain) =
        compose_ci_events_with(&jcfg_pub, &selected, Some(sp.session_factory(&pg))).unwrap();
    assert_eq!(instance, "primary");

    sp.on_sql(
        "FROM forge_agent.jenkins_events",
        ScriptedReply::Rows(Vec::new()),
    );
    assert!(lookup("homelab", "forge-native-candidate", &sha40('a'))
        .unwrap()
        .is_empty());

    let event = forge_ci_common::events::JenkinsEventEmit::create(
        forge_ci_common::events::JenkinsEventEmitParams {
            project_alias: "homelab".into(),
            jenkins_instance: "primary".into(),
            job_name: "forge-native-candidate".into(),
            delivery_id: "d-1".into(),
            event_kind: "build_completed".into(),
            occurred_at: "2026-12-05T12:00:00Z".into(),
            summary: "ok".into(),
            build_number: Some(42),
            build_result: Some("success".into()),
            ..Default::default()
        },
    )
    .unwrap();
    sp.on_sql(
        "forge_jenkins_api.emit_event",
        ScriptedReply::OptionalRow(Some(FixtureRow::new().json(
            "emit_event",
            json!({"event_id": Uuid::new_v4().to_string(), "sequence": 1, "replayed": false}),
        ))),
    );
    let _ = emitter.emit(&event);

    // 3. Jenkins + branch-first-v1 mode in create_publication_worker_with
    jcfg_pub.merge_enabled = true;
    jcfg_pub.native_delivery_mode = "branch-first-v1".into();
    let w2 = create_publication_worker_with(
        &jcfg_pub,
        Arc::new(AtomicBool::new(false)),
        Some(Box::new(StubObserver)),
        deps,
    )
    .unwrap();
    assert!(w2.native_ci.is_some());
}

struct MockMsg {
    subject: String,
    payload: Vec<u8>,
    count: i64,
    replies: Arc<Mutex<Vec<DeliveryReply>>>,
}
impl IoClient for MockMsg {
    type Request = DeliveryReply;
    type Response = ();
    type Error = DeliveryError;
    fn execute(&self, req: DeliveryReply) -> Result<(), DeliveryError> {
        self.replies.lock().unwrap().push(req);
        Ok(())
    }
}
impl TaskNotification for MockMsg {
    fn subject(&self) -> &str {
        &self.subject
    }
    fn payload(&self) -> &[u8] {
        &self.payload
    }
    fn ack_wait(&self) -> Duration {
        Duration::from_secs(30)
    }
    fn delivery_count(&self) -> Result<i64, DeliveryError> {
        Ok(self.count)
    }
}

struct MockPull(Mutex<VecDeque<Option<MockMsg>>>);
impl TaskPull for MockPull {
    fn pull(
        &self,
        _profile: &str,
        _wait: Duration,
    ) -> Result<Option<Box<dyn TaskNotification + '_>>, DeliveryError> {
        Ok(self
            .0
            .lock()
            .unwrap()
            .pop_front()
            .flatten()
            .map(|m| Box::new(m) as Box<dyn TaskNotification + '_>))
    }
}

#[test]
fn task_delivery_covers_empty_acquired_resolved_deferred_and_errors() {
    let sp = ScriptedSessionProvider::new();
    let pg = crate::PgConfig {
        user: "forge_coding_worker".into(),
        ..test_pg_config("alice")
    };
    sp.on_sql(
        "SELECT forge_schema_api.admit",
        ScriptedReply::OptionalRow(Some(FixtureRow::new().text("admit", "ready"))),
    );
    let replies = Arc::new(Mutex::new(Vec::new()));
    let task_id = Uuid::new_v4();
    let profile = "codex-primary".to_string();
    let ev = |kind: DeliveryKind| {
        let e = DeliveryEvent {
            event_id: Uuid::new_v4(),
            schema_version: 1,
            kind,
        };
        (e.subject(), e.to_payload().unwrap())
    };
    let (subj, payload_ok) = ev(DeliveryKind::TaskDispatch {
        task_id,
        profile: profile.clone(),
    });
    let (_, payload_wrong_prof) = ev(DeliveryKind::TaskDispatch {
        task_id,
        profile: "wrong-prof".into(),
    });
    let (rel_subj, rel_payload) = ev(DeliveryKind::ReleaseReady {
        version: "1.0.0".into(),
        roles: vec!["worker".into()],
    });
    let pull = MockPull(Mutex::new(VecDeque::from([
        None,
        Some(MockMsg {
            subject: subj.clone(),
            payload: payload_ok,
            count: 1,
            replies: replies.clone(),
        }),
        Some(MockMsg {
            subject: subj,
            payload: payload_wrong_prof,
            count: 1,
            replies: replies.clone(),
        }),
        Some(MockMsg {
            subject: rel_subj,
            payload: rel_payload,
            count: 1,
            replies: replies.clone(),
        }),
    ])));

    let mut deliv =
        WorkerDelivery::with_transport(Box::new(pull), sp.admitted_session_factory(&pg));
    let inc = Uuid::new_v4().to_string();
    assert!(deliv.claim("w1", &inc, &[]).unwrap().is_none());
    assert!(deliv
        .claim("w1", &inc, std::slice::from_ref(&profile))
        .unwrap()
        .is_none());

    sp.on_sql(
        "SELECT forge_coding_worker_api.claim_dispatch",
        ScriptedReply::OptionalRow(Some(
            FixtureRow::new().json("claim_dispatch", json!({"disposition": "resolved"})),
        )),
    );
    assert!(deliv
        .claim("w1", &inc, std::slice::from_ref(&profile))
        .unwrap()
        .is_none());
    assert!(deliv
        .claim("w1", &inc, std::slice::from_ref(&profile))
        .is_err());
    assert!(deliv
        .claim("w1", &inc, std::slice::from_ref(&profile))
        .is_err());
    assert_eq!(replies.lock().unwrap().len(), 1);
}

#[test]
fn workspace_jobs_sync_and_repair_orders_cover_outcomes_offline() {
    let sp = ScriptedSessionProvider::new();
    let assign = Assignment {
        scope: SyncScope {
            owner: "alice".into(),
            project: "homelab".into(),
            agent: "codex".into(),
        },
        namespace: "forge-ws".into(),
        claim: "pvc-homelab-codex".into(),
        branch: "feature/codex".into(),
    };
    let holder = Uuid::new_v4();
    let lease = Uuid::new_v4();
    let job_uid = Uuid::new_v4();
    let pod_uid = Uuid::new_v4();
    let task_id = Uuid::new_v4();
    let main_rev = sha40('a');
    let feat_rev = sha40('b');

    let orders = WorkspaceOrders::new(Arc::new(sp.clone()), assign.clone(), holder);
    let sync = SyncOrders(orders.clone());
    let repair = RepairOrders(orders);

    // Invalid identities rejected without touching SQL
    assert!(matches!(
        sync.execute(SyncAttempt {
            scope: assign.scope.clone(),
            lease: Uuid::nil(),
            main_revision: main_rev.clone(),
        }),
        Err(JobError::Uncertain(_))
    ));
    assert!(repair
        .execute(RepairLease {
            assignment: assign.clone(),
            lease: Uuid::nil(),
            repair: Repair {
                task_id,
                conflict: Conflict {
                    main_revision: main_rev.clone(),
                    feature_revision: feat_rev.clone(),
                    paths: vec!["a".into()],
                },
                stage: RepairStage::First,
            },
        })
        .is_err());

    let sync_intent = |l: Uuid| json!({"assignment": assign, "kind": "Sync", "main": main_rev, "lease": l, "repair": serde_json::Value::Null});
    let pod_json = |phase: &str, oom: bool| {
        let term = if oom {
            json!({"reason": "OOMKilled", "exitCode": 137, "finishedAt": "2026-12-05T12:00:00Z"})
        } else {
            json!({"reason": "Completed", "exitCode": 0, "finishedAt": "2026-12-05T12:00:00Z"})
        };
        json!({
            "apiVersion": "v1",
            "kind": "Pod",
            "metadata": {
                "namespace": "forge-ws",
                "uid": pod_uid.to_string(),
                "ownerReferences": [{"apiVersion": "batch/v1", "kind": "Job", "uid": job_uid.to_string(), "controller": true}]
            },
            "spec": {"containers": [{"name": "writer"}]},
            "status": {
                "phase": phase,
                "containerStatuses": [{"name": "writer", "state": {"terminated": term}}]
            }
        })
    };

    sp.on_sql_sequence(
        "SELECT forge_agent.admit_workspace_job",
        [
            ScriptedReply::json_col(
                json!({"intent": sync_intent(lease), "result": serde_json::Value::Null}),
            ),
            ScriptedReply::json_col(json!({
                "intent": sync_intent(lease),
                "job_uid": job_uid.to_string(),
                "pod_uid": pod_uid.to_string(),
                "result": {"outcome": {"status": "oom_killed"}, "pod": pod_json("Failed", true)}
            })),
        ],
    );
    let att = SyncAttempt {
        scope: assign.scope.clone(),
        lease,
        main_revision: main_rev.clone(),
    };
    assert_eq!(sync.execute(att.clone()).unwrap(), JobOutcome::Pending);
    assert_eq!(sync.execute(att).unwrap_err(), JobError::WriterOom);

    let rep_val = Repair {
        task_id,
        conflict: Conflict {
            main_revision: main_rev.clone(),
            feature_revision: feat_rev.clone(),
            paths: vec!["src/lib.rs".into()],
        },
        stage: RepairStage::Aborting {
            first_error: "e1".into(),
            retry_error: "e2".into(),
        },
    };
    let rep_intent = json!({"assignment": assign, "kind": "Repair", "main": main_rev, "lease": lease, "repair": rep_val});
    sp.push_optional(Some(FixtureRow::new().json(
        "admit_workspace_job",
        json!({
            "intent": rep_intent,
            "job_uid": job_uid.to_string(),
            "pod_uid": pod_uid.to_string(),
            "result": {"outcome": {"status": "oom_killed"}, "pod": pod_json("Failed", true)}
        }),
    )));
    let obs = repair
        .execute(RepairLease {
            assignment: assign.clone(),
            lease,
            repair: rep_val.clone(),
        })
        .unwrap();
    assert!(matches!(
        obs,
        RepairObservation::Stopped {
            outcome: RepairStop::AbortOom,
            ..
        }
    ));

    // Additional SyncOrders & RepairOrders WriterMessage outcomes
    let pod_with_msg = |msg: &WriterMessage| {
        let msg_str = serde_json::to_string(msg).unwrap();
        json!({
            "apiVersion": "v1",
            "kind": "Pod",
            "metadata": {
                "namespace": "forge-ws",
                "uid": pod_uid.to_string(),
                "ownerReferences": [{"apiVersion": "batch/v1", "kind": "Job", "uid": job_uid.to_string(), "controller": true}]
            },
            "spec": {"containers": [{"name": "writer"}]},
            "status": {
                "phase": "Succeeded",
                "containerStatuses": [{"name": "writer", "state": {"terminated": {"reason": "Completed", "exitCode": 0, "finishedAt": "2026-12-05T12:00:00Z", "message": msg_str}}}]
            }
        })
    };

    let sync_att = SyncAttempt {
        scope: assign.scope.clone(),
        lease,
        main_revision: main_rev.clone(),
    };
    let pub_outcome = WorkspaceJobResult::Published {
        main_revision: main_rev.clone(),
        feature_revision: feat_rev.clone(),
    };
    let pub_msg = WriterMessage::Prepared {
        checkout: CheckoutReceipt {
            attempt: sync_att.clone(),
            assigned_branch: "feature/codex".into(),
            fetched_feature: sha40('c'),
            checkpoint: sha40('d'),
            candidate: feat_rev.clone(),
            candidate_tree: sha40('e'),
            bundle: None,
        },
    };
    let conflict_obj = Conflict {
        main_revision: main_rev.clone(),
        feature_revision: feat_rev.clone(),
        paths: vec!["src/lib.rs".into()],
    };
    let remote_rev = sha40('f');

    sp.on_sql_sequence(
        "SELECT forge_agent.admit_workspace_job",
        [
            ScriptedReply::json_col(json!({
                "intent": sync_intent(lease),
                "job_uid": job_uid.to_string(),
                "pod_uid": pod_uid.to_string(),
                "result": {"outcome": pub_outcome, "pod": pod_with_msg(&pub_msg)}
            })),
            ScriptedReply::json_col(json!({
                "intent": sync_intent(lease),
                "job_uid": job_uid.to_string(),
                "pod_uid": pod_uid.to_string(),
                "result": {
                    "outcome": WorkspaceJobResult::RemoteChanged { observed: remote_rev.clone() },
                    "pod": pod_with_msg(&WriterMessage::RemoteChanged { observed: remote_rev.clone() })
                }
            })),
            ScriptedReply::json_col(json!({
                "intent": sync_intent(lease),
                "job_uid": job_uid.to_string(),
                "pod_uid": pod_uid.to_string(),
                "result": {
                    "outcome": WorkspaceJobResult::Conflict { conflict: conflict_obj.clone() },
                    "pod": pod_with_msg(&WriterMessage::Conflict { conflict: conflict_obj.clone() })
                }
            })),
            ScriptedReply::json_col(json!({
                "intent": sync_intent(lease),
                "job_uid": job_uid.to_string(),
                "pod_uid": pod_uid.to_string(),
                "result": {
                    "outcome": WorkspaceJobResult::Retry { reason: "transient".into() },
                    "pod": pod_with_msg(&WriterMessage::Retry { reason: "transient".into() })
                }
            })),
        ],
    );
    assert_eq!(
        sync.execute(sync_att.clone()).unwrap(),
        JobOutcome::Synced {
            main_revision: main_rev.clone()
        }
    );
    assert_eq!(
        sync.execute(sync_att.clone()).unwrap_err(),
        JobError::MainChanged(remote_rev)
    );
    assert_eq!(
        sync.execute(sync_att.clone()).unwrap_err(),
        JobError::Conflict(conflict_obj.clone())
    );
    assert_eq!(
        sync.execute(sync_att).unwrap_err(),
        JobError::Retryable("transient".into())
    );

    let cont_rep = Repair {
        task_id,
        conflict: conflict_obj.clone(),
        stage: RepairStage::First,
    };
    let cont_intent = json!({"assignment": assign, "kind": "Repair", "main": main_rev, "lease": lease, "repair": cont_rep});
    let abort_intent = rep_intent;
    let rep_checkout = CheckoutReceipt {
        attempt: SyncAttempt {
            scope: assign.scope.clone(),
            lease: task_id,
            main_revision: main_rev.clone(),
        },
        assigned_branch: "feature/codex".into(),
        fetched_feature: sha40('c'),
        checkpoint: sha40('d'),
        candidate: feat_rev.clone(),
        candidate_tree: sha40('e'),
        bundle: None,
    };
    sp.on_sql_sequence(
        "SELECT forge_agent.admit_workspace_job",
        [
            ScriptedReply::json_col(json!({
                "intent": cont_intent,
                "job_uid": job_uid.to_string(),
                "pod_uid": pod_uid.to_string(),
                "result": {
                    "outcome": WorkspaceJobResult::Conflict { conflict: conflict_obj.clone() },
                    "pod": pod_with_msg(&WriterMessage::Conflict { conflict: conflict_obj.clone() })
                }
            })),
            ScriptedReply::json_col(json!({
                "intent": cont_intent,
                "job_uid": job_uid.to_string(),
                "pod_uid": pod_uid.to_string(),
                "result": {
                    "outcome": WorkspaceJobResult::Retry { reason: "net".into() },
                    "pod": pod_with_msg(&WriterMessage::Retry { reason: "net".into() })
                }
            })),
            ScriptedReply::json_col(json!({
                "intent": cont_intent,
                "job_uid": job_uid.to_string(),
                "pod_uid": pod_uid.to_string(),
                "result": {"outcome": pub_outcome, "pod": pod_with_msg(&WriterMessage::Prepared { checkout: rep_checkout })}
            })),
            ScriptedReply::json_col(json!({
                "intent": abort_intent,
                "job_uid": job_uid.to_string(),
                "pod_uid": pod_uid.to_string(),
                "result": {
                    "outcome": WorkspaceJobResult::Aborted { checkpoint: feat_rev.clone() },
                    "pod": pod_with_msg(&WriterMessage::Aborted { checkpoint: feat_rev.clone() })
                }
            })),
        ],
    );
    assert!(matches!(
        repair
            .execute(RepairLease {
                assignment: assign.clone(),
                lease,
                repair: cont_rep.clone()
            })
            .unwrap(),
        RepairObservation::Stopped {
            outcome: RepairStop::Failure(_),
            ..
        }
    ));
    assert!(matches!(
        repair
            .execute(RepairLease {
                assignment: assign.clone(),
                lease,
                repair: cont_rep.clone()
            })
            .unwrap(),
        RepairObservation::Stopped {
            outcome: RepairStop::Failure(_),
            ..
        }
    ));
    assert!(matches!(
        repair
            .execute(RepairLease {
                assignment: assign.clone(),
                lease,
                repair: cont_rep
            })
            .unwrap(),
        RepairObservation::Verified { .. }
    ));
    assert!(matches!(
        repair
            .execute(RepairLease {
                assignment: assign,
                lease,
                repair: rep_val
            })
            .unwrap(),
        RepairObservation::Stopped {
            outcome: RepairStop::Restored(_),
            ..
        }
    ));
}

#[test]
fn runner_delivery_repair_hooks_and_facade_git_run_offline() {
    use forge_clients::boot::{register as register_clients, CoreMode, FacadeConfig};
    use forge_clients::process::boot::memory::MemoryProcessClient;
    use forge_core::bootstrap::Registry;

    let tmp = TempDir::new("hooks");
    let mem = MemoryProcessClient::new();
    mem.push_exit(0, b"head\n", b"");
    let frozen = Registry::new()
        .register(
            register_clients(FacadeConfig::empty().with_process(CoreMode::memory(mem))).unwrap(),
        )
        .unwrap()
        .freeze()
        .unwrap();
    let facade = frozen.into_factories().1.create().unwrap();
    let out = crate::boot::publication_composition::git_bytes_timeout_with_facade(
        &facade,
        &tmp.0,
        &["rev-parse", "HEAD"],
        5.0,
    )
    .unwrap();
    assert_eq!(out, b"head\n");

    let work_cfg = forge_work::work_config::parse_work_config(&json!({
        "owner": "hooks-owner",
        "allowed_projects": ["homelab"],
        "allowed_modes": ["plan", "review", "implement"],
        "profiles": {
            "grok-primary": {"backend": "grok", "model": "fixture", "resource_profile": "forge-coding-v10", "branch": "feature/grok", "execution_enabled": true},
            "codex-author": {"backend": "codex", "model": "gpt-5", "resource_profile": "forge-coding-v10", "branch": "feature/codex"},
            "codex-primary": {"backend": "codex", "model": "gpt-5", "resource_profile": "forge-coding-v10"}
        },
        "project_workflows": {"homelab": {"author_profile": "grok-primary", "reviewer_profile": "codex-primary"}},
        "workflow_policy_compatibility": "forge-frozen-workflow-roles-v1",
        "delivery_enabled": true,
        "delivery_repair_projects": ["homelab"],
        "delivery_repair_authors": {"homelab": "codex-author"}
    }))
    .unwrap();

    let sp = ScriptedSessionProvider::new();
    sp.set_fallback(ScriptedReply::Rows(Vec::new()));
    let pg = test_pg_config("hooks-owner");
    let runner = crate::boot::runner_composition::create_work_service_with(
        &work_cfg,
        sp.session_factory(&pg),
    )
    .unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let handle = runner
        .workflow_thread
        .spawn(Arc::clone(&runner.service), Arc::clone(&stop));
    std::thread::sleep(Duration::from_millis(40));
    stop.store(true, std::sync::atomic::Ordering::SeqCst);
    let _ = handle.join();
}
