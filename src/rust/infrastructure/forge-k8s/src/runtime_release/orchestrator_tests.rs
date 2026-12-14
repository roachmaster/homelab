use super::{
    classify_delivery_error, consume_orchestrator_batch_inner as consume_orchestrator_batch,
    ensure_orchestrator_consumer_policy, list_dead_letters, parse_dead_letter_record,
    parse_max_deliver, parse_readiness_bound, parse_restart_payload, payload_sha256_hex,
    validate_request, ConsumerBatchConfig, DeadLetterReasonKind, DefectRecord, DeliveryDisposition,
    DeliveryFailureClass, DeployRequest, DeployResponse, FsOwnedPointer, JetStreamDefectSink,
    OrchestratorOutcome, PointerRequest, PointerResponse, RecoveryClaim, RecoveryOutcome,
    RecoveryPort, RecoveryRecord, RecoveryRequest, RecoveryResponse, ReleaseOrchestrator,
    RestartRequest, Settlement, DEFECT_STREAM, ORCHESTRATOR_CONSUMER, ORCHESTRATOR_DLQ_KIND,
    ORCHESTRATOR_DLQ_SUBJECT, ORCHESTRATOR_MAX_DELIVER, ORCHESTRATOR_READY_TIMEOUT_ENV,
    ORCHESTRATOR_RETRY_BACKOFF, RELEASE_RESTART_BOUND,
};
use crate::error::K8sError;
use forge_clients::fs::{
    FsConfig, FsOps, FsRequest, FsResponse, FsService, MemoryFsClient, SystemFsClient,
};
use forge_clients::jetstream::memory::{AckAction, ScriptedDeliverySpec, ScriptedJetStreamDriver};
use forge_clients::jetstream::{JetStreamSession, ORCHESTRATOR_STREAM};
use forge_core::io_client::IoClient;
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

const TEST_RESTART_BOUND: Duration = Duration::from_secs(1);

fn version(seq: u64) -> String {
    format!("{seq:06}-abcdef01")
}

fn request(role: &str, namespace: &str, deployment: &str, seq: u64, epoch: u32) -> RestartRequest {
    RestartRequest {
        event_id: format!("00000000-0000-4000-8000-{seq:012}"),
        service_role: role.into(),
        namespace: namespace.into(),
        deployment: deployment.into(),
        from_version: (seq > 1).then(|| version(seq - 1)),
        target_version: version(seq),
        abi_epoch: epoch,
        staged_manifest_sha256: "ab".repeat(32),
    }
}

#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<String>>>);

impl Log {
    fn push(&self, entry: impl Into<String>) {
        self.0.lock().expect("log").push(entry.into());
    }

    fn entries(&self) -> Vec<String> {
        self.0.lock().expect("log").clone()
    }
}

struct ScriptedDeploy {
    log: Log,
    ready: bool,
    expected_bound: Duration,
}

impl IoClient for ScriptedDeploy {
    type Request = DeployRequest;
    type Response = DeployResponse;
    type Error = K8sError;

    fn execute(&self, request: DeployRequest) -> Result<DeployResponse, K8sError> {
        match request {
            DeployRequest::Restart { deployment, .. } => {
                self.log.push(format!("restart:{deployment}"));
                Ok(DeployResponse::Restarted)
            }
            DeployRequest::WatchReadiness {
                deployment, bound, ..
            } => {
                assert_eq!(bound, self.expected_bound);
                self.log.push(format!("watch:{deployment}"));
                Ok(DeployResponse::Readiness {
                    ready: self.ready,
                    startup_log: if self.ready {
                        "ready".into()
                    } else {
                        "probe timed out".into()
                    },
                })
            }
        }
    }
}

struct ScriptedPointer {
    log: Log,
}

impl IoClient for ScriptedPointer {
    type Request = PointerRequest;
    type Response = PointerResponse;
    type Error = K8sError;

    fn execute(&self, request: PointerRequest) -> Result<PointerResponse, K8sError> {
        match request {
            PointerRequest::EnsureLatest { .. } => Ok(PointerResponse::LatestEnsured),
            PointerRequest::RevertLatestToPrevious { role } => {
                self.log.push(format!("revert:{role}"));
                Ok(PointerResponse::Reverted {
                    previous_version: version(1),
                })
            }
            PointerRequest::PruneExcept { role, .. } => {
                self.log.push(format!("prune:{role}"));
                Ok(PointerResponse::Pruned {
                    removed: Vec::new(),
                })
            }
        }
    }
}

struct ScriptedDefects {
    log: Log,
    records: Arc<Mutex<Vec<DefectRecord>>>,
}

impl IoClient for ScriptedDefects {
    type Request = DefectRecord;
    type Response = ();
    type Error = K8sError;

    fn execute(&self, request: DefectRecord) -> Result<(), K8sError> {
        self.log.push(format!("defect:{}", request.subject));
        self.records.lock().expect("defects").push(request);
        Ok(())
    }
}

struct Harness {
    log: Log,
    defects: Arc<Mutex<Vec<DefectRecord>>>,
    orchestrator: ReleaseOrchestrator<ScriptedDeploy, ScriptedPointer, ScriptedDefects>,
}

fn harness(ready: bool) -> Harness {
    let log = Log::default();
    let defects = Arc::new(Mutex::new(Vec::new()));
    let orchestrator = ReleaseOrchestrator::with_readiness_bound(
        ScriptedDeploy {
            log: log.clone(),
            ready,
            expected_bound: TEST_RESTART_BOUND,
        },
        ScriptedPointer { log: log.clone() },
        ScriptedDefects {
            log: log.clone(),
            records: Arc::clone(&defects),
        },
        TEST_RESTART_BOUND,
    );
    Harness {
        log,
        defects,
        orchestrator,
    }
}

#[test]
fn dependency_order_restarts_prerequisites_before_later_services() {
    let mut harness = harness(true);
    let outcomes = harness
        .orchestrator
        .drive(vec![
            request("portal", "mission-control", "forge-portal", 2, 4),
            request("event-relay", "cicd", "forge-event-relay", 2, 4),
            request("pg-proxy", "database", "forge-pg-proxy", 2, 4),
        ])
        .unwrap();
    assert_eq!(
        outcomes
            .iter()
            .map(|outcome| outcome.service_role.as_str())
            .collect::<Vec<_>>(),
        vec!["pg-proxy", "event-relay", "portal"]
    );
    assert!(outcomes
        .iter()
        .all(|outcome| matches!(outcome.settlement, Settlement::Activated { .. })));
    assert_eq!(
        harness.log.entries(),
        vec![
            "restart:forge-pg-proxy",
            "watch:forge-pg-proxy",
            "prune:pg-proxy",
            "restart:forge-event-relay",
            "watch:forge-event-relay",
            "prune:event-relay",
            "restart:forge-portal",
            "watch:forge-portal",
            "prune:portal",
        ]
    );
}

#[test]
fn readiness_watch_activates_without_revert_or_defect() {
    let mut harness = harness(true);
    let outcomes = harness
        .orchestrator
        .drive(vec![request("mcp", "mission-control", "forge-mcp", 3, 4)])
        .unwrap();
    assert_eq!(
        outcomes,
        vec![OrchestratorOutcome {
            service_role: "mcp".into(),
            settlement: Settlement::Activated {
                version: version(3),
            },
        }]
    );
    assert!(harness.defects.lock().unwrap().is_empty());
    assert!(!harness
        .log
        .entries()
        .iter()
        .any(|entry| entry.starts_with("revert:")));
    assert_eq!(
        harness.orchestrator.activated_version("mcp"),
        Some(version(3).as_str())
    );
}

#[test]
fn startup_failure_reverts_latest_and_files_one_release_defect() {
    let mut harness = harness(false);
    let outcomes = harness
        .orchestrator
        .drive(vec![request(
            "pg-proxy",
            "database",
            "forge-pg-proxy",
            2,
            5,
        )])
        .unwrap();
    assert_eq!(
        outcomes,
        vec![OrchestratorOutcome {
            service_role: "pg-proxy".into(),
            settlement: Settlement::RolledBack {
                previous_version: Some(version(1)),
            },
        }]
    );
    let entries = harness.log.entries();
    let revert_at = entries
        .iter()
        .position(|entry| entry == "revert:pg-proxy")
        .unwrap();
    let defect_at = entries
        .iter()
        .position(|entry| entry == "defect:forge.defects.release.pg-proxy")
        .unwrap();
    assert!(revert_at < defect_at);
    assert_eq!(
        entries
            .iter()
            .filter(|entry| entry.starts_with("watch:"))
            .count(),
        2,
        "failed boot and previous slice are both watched inside the bound"
    );
    let defects = harness.defects.lock().unwrap();
    assert_eq!(defects.len(), 1);
    assert_eq!(defects[0].stream, "FORGE_DEFECTS");
    let body: serde_json::Value = serde_json::from_slice(&defects[0].payload).unwrap();
    assert_eq!(body["failed_tier"], "release");
    assert_eq!(body["reverted"], true);
    assert_eq!(body["previous_version"], version(1));
    assert_eq!(body["startup_log"], "probe timed out");
    assert_eq!(body["rca"]["role"], "pg-proxy");
    assert_eq!(body["rca"]["version"], version(2));
    assert_eq!(body["rca"]["failure_signal"], "probe timed out");
    assert!(!harness.orchestrator.is_pending("pg-proxy"));
}

#[test]
fn abi_epoch_increment_releases_coupled_roles_together() {
    let mut harness = harness(true);
    harness
        .orchestrator
        .drive(vec![
            request("pg-proxy", "database", "forge-pg-proxy", 1, 4),
            request("event-relay", "cicd", "forge-event-relay", 1, 4),
            request(
                "source-agent",
                "mission-control",
                "forge-source-agent",
                1,
                4,
            ),
            request("portal", "mission-control", "forge-portal", 1, 4),
        ])
        .unwrap();
    harness.log.0.lock().unwrap().clear();
    let held = harness
        .orchestrator
        .drive(vec![request(
            "portal",
            "mission-control",
            "forge-portal",
            2,
            5,
        )])
        .unwrap();
    assert!(held.is_empty());
    assert!(harness.orchestrator.is_pending("portal"));
    let outcomes = harness
        .orchestrator
        .drive(vec![request(
            "source-agent",
            "mission-control",
            "forge-source-agent",
            2,
            5,
        )])
        .unwrap();
    assert_eq!(
        outcomes
            .iter()
            .map(|outcome| outcome.service_role.as_str())
            .collect::<Vec<_>>(),
        vec!["source-agent", "portal"]
    );
    let entries = harness.log.entries();
    let first_watch = entries
        .iter()
        .position(|entry| entry.starts_with("watch:"))
        .unwrap();
    assert!(
        entries[..first_watch]
            .iter()
            .filter(|entry| entry.starts_with("restart:"))
            .count()
            == 2,
        "coupled roles restart before either readiness watch: {entries:?}"
    );
}

#[test]
fn unknown_deployment_is_refused_before_any_port_call() {
    let mut harness = harness(true);
    let mut forged = request("portal", "mission-control", "forge-portal", 2, 4);
    forged.deployment = "kube-system".into();
    let err = harness.orchestrator.drive(vec![forged]).unwrap_err();
    assert!(matches!(err, K8sError::Validation(_)));
    assert!(harness.log.entries().is_empty());
}

#[test]
fn payload_parser_accepts_the_ten_field_restart_contract() {
    let request = request("ci", "cicd", "forge-ci-planner", 8, 2);
    let mut body = serde_json::json!({
        "schema_version": 1,
        "event_id": request.event_id,
        "kind": "release.service.restart_request@1",
        "service_role": request.service_role,
        "namespace": request.namespace,
        "deployment": request.deployment,
        "from_version": request.from_version,
        "target_version": request.target_version,
        "abi_epoch": request.abi_epoch,
        "staged_manifest_sha256": request.staged_manifest_sha256,
    });
    let parsed = parse_restart_payload(&serde_json::to_vec(&body).unwrap()).unwrap();
    assert_eq!(parsed, request);
    body.as_object_mut()
        .unwrap()
        .insert("extra".into(), serde_json::json!(true));
    assert!(parse_restart_payload(&serde_json::to_vec(&body).unwrap()).is_err());
    assert!(validate_request(&request).is_ok());
}

#[test]
fn filesystem_pointer_rewrites_latest_onto_previous_and_prunes() {
    let fs = FsService::from_io(MemoryFsClient::new());
    let root = PathBuf::from("/owned/pg-proxy");
    let previous = version(1);
    let target = version(2);
    fs.execute(FsRequest::CreateDirAll(
        root.join("versions").join(&previous),
    ))
    .unwrap();
    fs.execute(FsRequest::CreateDirAll(root.join("versions").join(&target)))
        .unwrap();
    fs.execute(FsRequest::CreateDirAll(
        root.join("versions").join(version(9)),
    ))
    .unwrap();
    fs.execute(FsRequest::SymlinkDir {
        target: PathBuf::from(format!("versions/{previous}")),
        link: root.join("previous"),
    })
    .unwrap();
    fs.execute(FsRequest::SymlinkDir {
        target: PathBuf::from(format!("versions/{target}")),
        link: root.join("latest"),
    })
    .unwrap();
    let mut roots = BTreeMap::new();
    roots.insert("pg-proxy".into(), root.clone());
    let pointer = FsOwnedPointer::new(fs.clone(), roots);
    let reverted = pointer
        .execute(PointerRequest::RevertLatestToPrevious {
            role: "pg-proxy".into(),
        })
        .unwrap();
    assert_eq!(
        reverted,
        PointerResponse::Reverted {
            previous_version: previous.clone(),
        }
    );
    match fs
        .execute(FsRequest::ReadLink(root.join("latest")))
        .unwrap()
    {
        FsResponse::Path(target) => {
            assert_eq!(target, PathBuf::from(format!("versions/{previous}")))
        }
        other => panic!("unexpected {other:?}"),
    }
    let pruned = pointer
        .execute(PointerRequest::PruneExcept {
            role: "pg-proxy".into(),
            keep: vec![previous, target],
        })
        .unwrap();
    assert_eq!(
        pruned,
        PointerResponse::Pruned {
            removed: vec![version(9)],
        }
    );
}

#[cfg(unix)]
#[test]
fn rollback_then_redrive_reasserts_latest_before_restart() {
    struct BootingDeploy {
        fs: FsService,
        latest: PathBuf,
        boots: Arc<Mutex<Vec<PathBuf>>>,
        ready: bool,
    }

    impl IoClient for BootingDeploy {
        type Request = DeployRequest;
        type Response = DeployResponse;
        type Error = K8sError;

        fn execute(&self, request: DeployRequest) -> Result<DeployResponse, K8sError> {
            match request {
                DeployRequest::Restart { .. } => {
                    let FsResponse::Path(target) = self
                        .fs
                        .execute(FsRequest::ReadLink(self.latest.clone()))
                        .unwrap()
                    else {
                        panic!("missing latest symlink");
                    };
                    self.boots.lock().unwrap().push(target);
                    Ok(DeployResponse::Restarted)
                }
                DeployRequest::WatchReadiness { .. } => Ok(DeployResponse::Readiness {
                    ready: self.ready,
                    startup_log: String::new(),
                }),
            }
        }
    }

    let fs = FsService::from_io(SystemFsClient::new(FsConfig::default()));
    let role = "event-relay";
    let FsResponse::Path(root) = fs
        .execute(FsRequest::CreateTempDir {
            parent: None,
            prefix: "forge-orchestrator-redrive".into(),
        })
        .unwrap()
    else {
        panic!("missing fixture directory");
    };
    let latest = root.join("latest");
    let previous = PathBuf::from("versions").join(version(6));
    let target = PathBuf::from("versions").join(version(7));
    for (name, path) in [("previous", &previous), ("latest", &target)] {
        fs.execute(FsRequest::CreateDirAll(root.join(path)))
            .unwrap();
        fs.execute(FsRequest::SymlinkDir {
            target: path.clone(),
            link: root.join(name),
        })
        .unwrap();
    }

    let boots = Arc::new(Mutex::new(Vec::new()));
    let restart = request(role, "cicd", "forge-event-relay", 7, 5);
    let drive = |ready| {
        let mut orchestrator = ReleaseOrchestrator::new(
            BootingDeploy {
                fs: fs.clone(),
                latest: latest.clone(),
                boots: Arc::clone(&boots),
                ready,
            },
            FsOwnedPointer::new(fs.clone(), BTreeMap::from([(role.into(), root.clone())])),
            ScriptedDefects {
                log: Log::default(),
                records: Arc::default(),
            },
        );
        orchestrator
            .drive(vec![restart.clone()])
            .unwrap()
            .remove(0)
            .settlement
    };

    assert_eq!(
        drive(false),
        Settlement::RolledBack {
            previous_version: Some(version(6))
        }
    );
    assert_eq!(
        drive(true),
        Settlement::Activated {
            version: version(7)
        }
    );
    assert_eq!(*boots.lock().unwrap(), [target.clone(), previous, target]);
    fs.execute(FsRequest::RemoveDirAll(root)).unwrap();
}

struct RecordingDeploy {
    log: Log,
    observed_bounds: Arc<Mutex<Vec<Duration>>>,
    ready: bool,
}

impl IoClient for RecordingDeploy {
    type Request = DeployRequest;
    type Response = DeployResponse;
    type Error = K8sError;

    fn execute(&self, request: DeployRequest) -> Result<DeployResponse, K8sError> {
        match request {
            DeployRequest::Restart { deployment, .. } => {
                self.log.push(format!("restart:{deployment}"));
                Ok(DeployResponse::Restarted)
            }
            DeployRequest::WatchReadiness {
                deployment, bound, ..
            } => {
                self.observed_bounds.lock().expect("bounds").push(bound);
                self.log.push(format!("watch:{deployment}"));
                Ok(DeployResponse::Readiness {
                    ready: self.ready,
                    startup_log: if self.ready {
                        "ready".into()
                    } else {
                        "probe timed out".into()
                    },
                })
            }
        }
    }
}

struct SpyPointer<P> {
    log: Log,
    inner: P,
}

impl<P> IoClient for SpyPointer<P>
where
    P: IoClient<Request = PointerRequest, Response = PointerResponse, Error = K8sError>,
{
    type Request = PointerRequest;
    type Response = PointerResponse;
    type Error = K8sError;

    fn execute(&self, request: PointerRequest) -> Result<PointerResponse, K8sError> {
        match &request {
            PointerRequest::EnsureLatest { .. } => {}
            PointerRequest::RevertLatestToPrevious { role } => {
                self.log.push(format!("revert:{role}"));
            }
            PointerRequest::PruneExcept { role, .. } => {
                self.log.push(format!("prune:{role}"));
            }
        }
        self.inner.execute(request)
    }
}

#[test]
fn default_readiness_bound_is_120_seconds() {
    assert_eq!(RELEASE_RESTART_BOUND, Duration::from_secs(120));
    assert_eq!(
        ORCHESTRATOR_READY_TIMEOUT_ENV,
        "FORGE_ORCHESTRATOR_READY_TIMEOUT_SECS"
    );
    let log = Log::default();
    let observed_bounds = Arc::new(Mutex::new(Vec::new()));
    let defects = Arc::new(Mutex::new(Vec::new()));
    let mut orchestrator = ReleaseOrchestrator::new(
        RecordingDeploy {
            log: log.clone(),
            observed_bounds: Arc::clone(&observed_bounds),
            ready: true,
        },
        ScriptedPointer { log: log.clone() },
        ScriptedDefects {
            log,
            records: defects,
        },
    );
    assert_eq!(orchestrator.readiness_bound(), Duration::from_secs(120));
    orchestrator
        .drive(vec![request("mcp", "mission-control", "forge-mcp", 2, 4)])
        .unwrap();
    assert_eq!(
        *observed_bounds.lock().unwrap(),
        vec![Duration::from_secs(120)]
    );
}

#[test]
fn readiness_bound_config_parses_override_and_defaults_invalid_values_to_120s() {
    assert_eq!(parse_readiness_bound(None), Duration::from_secs(120));
    assert_eq!(parse_readiness_bound(Some("")), Duration::from_secs(120));
    assert_eq!(parse_readiness_bound(Some("   ")), Duration::from_secs(120));
    assert_eq!(parse_readiness_bound(Some("abc")), Duration::from_secs(120));
    assert_eq!(parse_readiness_bound(Some("-5")), Duration::from_secs(120));
    assert_eq!(parse_readiness_bound(Some("0")), Duration::from_secs(120));
    assert_eq!(parse_readiness_bound(Some("45")), Duration::from_secs(45));
    assert_eq!(
        parse_readiness_bound(Some(" 300 ")),
        Duration::from_secs(300)
    );

    let configured = parse_readiness_bound(Some("45"));
    let log = Log::default();
    let observed_bounds = Arc::new(Mutex::new(Vec::new()));
    let defects = Arc::new(Mutex::new(Vec::new()));
    let mut orchestrator = ReleaseOrchestrator::with_readiness_bound(
        RecordingDeploy {
            log: log.clone(),
            observed_bounds: Arc::clone(&observed_bounds),
            ready: true,
        },
        ScriptedPointer { log: log.clone() },
        ScriptedDefects {
            log,
            records: defects,
        },
        configured,
    );
    assert_eq!(orchestrator.readiness_bound(), Duration::from_secs(45));
    orchestrator
        .drive(vec![request("mcp", "mission-control", "forge-mcp", 2, 4)])
        .unwrap();
    assert_eq!(
        *observed_bounds.lock().unwrap(),
        vec![Duration::from_secs(45)]
    );
}

fn seed_latest_only<F: FsOps>(fs: &F, root: &std::path::Path, target: &str) {
    fs.execute(FsRequest::CreateDirAll(root.join("versions").join(target)))
        .unwrap();
    fs.execute(FsRequest::SymlinkDir {
        target: PathBuf::from(format!("versions/{target}")),
        link: root.join("latest"),
    })
    .unwrap();
}

fn assert_latest_link<F: FsOps>(fs: &F, root: &std::path::Path, target: &str) {
    match fs
        .execute(FsRequest::ReadLink(root.join("latest")))
        .unwrap()
    {
        FsResponse::Path(link_target) => {
            assert_eq!(link_target, PathBuf::from(format!("versions/{target}")))
        }
        other => panic!("unexpected {other:?}"),
    }
}

#[test]
fn first_cutover_rollback_without_from_version_skips_revert_and_records_unreverted_defect() {
    let log = Log::default();
    let observed_bounds = Arc::new(Mutex::new(Vec::new()));
    let defects = Arc::new(Mutex::new(Vec::new()));
    let fs = FsService::from_io(MemoryFsClient::new());
    let root = PathBuf::from("/owned/pg-proxy");
    let target = version(1);
    seed_latest_only(&fs, &root, &target);
    let roots = BTreeMap::from([("pg-proxy".into(), root.clone())]);

    let mut orchestrator = ReleaseOrchestrator::with_readiness_bound(
        RecordingDeploy {
            log: log.clone(),
            observed_bounds: Arc::clone(&observed_bounds),
            ready: false,
        },
        SpyPointer {
            log: log.clone(),
            inner: FsOwnedPointer::new(fs.clone(), roots),
        },
        ScriptedDefects {
            log: log.clone(),
            records: Arc::clone(&defects),
        },
        TEST_RESTART_BOUND,
    );
    let first_cutover = request("pg-proxy", "database", "forge-pg-proxy", 1, 5);
    assert_eq!(first_cutover.from_version, None);

    let outcomes = orchestrator.drive(vec![first_cutover]).unwrap();
    assert_eq!(
        outcomes,
        vec![OrchestratorOutcome {
            service_role: "pg-proxy".into(),
            settlement: Settlement::RolledBack {
                previous_version: None,
            },
        }]
    );
    assert_eq!(
        log.entries(),
        vec![
            "restart:forge-pg-proxy",
            "watch:forge-pg-proxy",
            "defect:forge.defects.release.pg-proxy",
        ]
    );
    assert_eq!(*observed_bounds.lock().unwrap(), vec![TEST_RESTART_BOUND]);
    assert_latest_link(&fs, &root, &target);
    let defects = defects.lock().unwrap();
    assert_eq!(defects.len(), 1);
    assert_eq!(defects[0].stream, "FORGE_DEFECTS");
    let body: serde_json::Value = serde_json::from_slice(&defects[0].payload).unwrap();
    assert_eq!(body["failed_tier"], "release");
    assert_eq!(body["reverted"], false);
    assert!(body["previous_version"].is_null());
    assert_eq!(body["startup_log"], "probe timed out");
    assert!(!orchestrator.is_pending("pg-proxy"));
}

#[test]
fn rollback_with_from_version_some_and_missing_previous_pointer_completes_ok_without_revert() {
    let log = Log::default();
    let observed_bounds = Arc::new(Mutex::new(Vec::new()));
    let defects = Arc::new(Mutex::new(Vec::new()));
    let fs = FsService::from_io(MemoryFsClient::new());
    let root = PathBuf::from("/owned/pg-proxy");
    let target = version(2);
    seed_latest_only(&fs, &root, &target);
    let roots = BTreeMap::from([("pg-proxy".into(), root.clone())]);

    let mut orchestrator = ReleaseOrchestrator::with_readiness_bound(
        RecordingDeploy {
            log: log.clone(),
            observed_bounds: Arc::clone(&observed_bounds),
            ready: false,
        },
        FsOwnedPointer::new(fs.clone(), roots),
        ScriptedDefects {
            log: log.clone(),
            records: Arc::clone(&defects),
        },
        TEST_RESTART_BOUND,
    );
    let req = request("pg-proxy", "database", "forge-pg-proxy", 2, 5);
    assert_eq!(req.from_version, Some(version(1)));

    let outcomes = orchestrator.drive(vec![req]).unwrap();
    assert_eq!(
        outcomes,
        vec![OrchestratorOutcome {
            service_role: "pg-proxy".into(),
            settlement: Settlement::RolledBack {
                previous_version: None,
            },
        }]
    );
    assert_eq!(
        log.entries(),
        vec![
            "restart:forge-pg-proxy",
            "watch:forge-pg-proxy",
            "defect:forge.defects.release.pg-proxy",
        ]
    );
    assert_eq!(*observed_bounds.lock().unwrap(), vec![TEST_RESTART_BOUND]);
    assert_latest_link(&fs, &root, &target);
    let defects = defects.lock().unwrap();
    assert_eq!(defects.len(), 1);
    let body: serde_json::Value = serde_json::from_slice(&defects[0].payload).unwrap();
    assert_eq!(body["failed_tier"], "release");
    assert_eq!(body["reverted"], false);
    assert!(body["previous_version"].is_null());
    assert!(!orchestrator.is_pending("pg-proxy"));
}

#[cfg(unix)]
#[test]
fn system_fs_pointer_returns_no_previous_without_mutating_latest_when_previous_is_absent() {
    let dir = std::env::temp_dir().join(format!(
        "forge-orchestrator-no-prev-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let target = version(2);
    let fs = FsService::from_io(SystemFsClient::new(FsConfig::default()));
    seed_latest_only(&fs, &dir, &target);
    let pointer = FsOwnedPointer::new(
        fs.clone(),
        BTreeMap::from([("pg-proxy".into(), dir.clone())]),
    );

    let response = pointer
        .execute(PointerRequest::RevertLatestToPrevious {
            role: "pg-proxy".into(),
        })
        .unwrap();
    assert_eq!(response, PointerResponse::NoPrevious);
    assert_latest_link(&fs, &dir, &target);
    let _ = std::fs::remove_dir_all(&dir);
}

fn valid_payload_bytes(req: &RestartRequest) -> Vec<u8> {
    serde_json::to_vec(&serde_json::json!({
        "schema_version": 1,
        "event_id": req.event_id,
        "kind": "release.service.restart_request@1",
        "service_role": req.service_role,
        "namespace": req.namespace,
        "deployment": req.deployment,
        "from_version": req.from_version,
        "target_version": req.target_version,
        "abi_epoch": req.abi_epoch,
        "staged_manifest_sha256": req.staged_manifest_sha256,
    }))
    .unwrap()
}

fn delivery_spec(
    subject: &str,
    payload: Vec<u8>,
    stream_sequence: u64,
    delivered: i64,
) -> ScriptedDeliverySpec {
    let mut spec =
        ScriptedDeliverySpec::simple(ORCHESTRATOR_STREAM, ORCHESTRATOR_CONSUMER, subject, payload);
    spec.stream_sequence = stream_sequence;
    spec.delivered = delivered;
    spec
}

fn fast_batch_config(max_deliver: i64) -> ConsumerBatchConfig {
    ConsumerBatchConfig {
        max_deliver,
        retry_backoff: ORCHESTRATOR_RETRY_BACKOFF,
        initial_wait: Duration::from_millis(50),
        drain_wait: Duration::from_millis(10),
    }
}

struct FlakyDeploy {
    log: Log,
    expected_bound: Duration,
    fail_deployments: Arc<Mutex<BTreeMap<String, usize>>>,
    error_message: String,
}

impl IoClient for FlakyDeploy {
    type Request = DeployRequest;
    type Response = DeployResponse;
    type Error = K8sError;

    fn execute(&self, request: DeployRequest) -> Result<DeployResponse, K8sError> {
        match request {
            DeployRequest::Restart { deployment, .. } => {
                let mut map = self.fail_deployments.lock().expect("fail map");
                if let Some(remaining) = map.get_mut(&deployment) {
                    if *remaining > 0 {
                        *remaining -= 1;
                        self.log.push(format!("restart_err:{deployment}"));
                        return Err(K8sError::HttpProbe(self.error_message.clone()));
                    }
                }
                self.log.push(format!("restart:{deployment}"));
                Ok(DeployResponse::Restarted)
            }
            DeployRequest::WatchReadiness {
                deployment, bound, ..
            } => {
                assert_eq!(bound, self.expected_bound);
                self.log.push(format!("watch:{deployment}"));
                Ok(DeployResponse::Readiness {
                    ready: true,
                    startup_log: "ready".into(),
                })
            }
        }
    }
}

#[test]
fn delivery_event_envelope_payload_is_accepted() {
    // The kernel outbox relay publishes the forge-work DeliveryEvent
    // envelope, which carries two fields beyond the bare broker payload
    // (promotion_seq, coupled_roles). Reproduces the live 2026-12-13
    // stall: every admitted restart request was dead-lettered with
    // "restart payload must have 10 fields" before this fix.
    let req = request("ci", "cicd", "forge-ci-planner", 6, 12);
    let envelope = serde_json::to_vec(&serde_json::json!({
        "schema_version": 1,
        "event_id": req.event_id,
        "kind": "release.service.restart_request@1",
        "service_role": req.service_role,
        "namespace": req.namespace,
        "deployment": req.deployment,
        "from_version": req.from_version,
        "target_version": req.target_version,
        "promotion_seq": 6,
        "abi_epoch": req.abi_epoch,
        "staged_manifest_sha256": req.staged_manifest_sha256,
        "coupled_roles": [["pg-proxy", "event-relay"], ["portal", "source-agent"]],
    }))
    .unwrap();
    let parsed = parse_restart_payload(&envelope).unwrap();
    assert_eq!(parsed.event_id, req.event_id);
    assert_eq!(parsed.service_role, "ci");
    assert_eq!(parsed.deployment, "forge-ci-planner");
    assert_eq!(parsed.target_version, req.target_version);
    assert_eq!(parsed.abi_epoch, req.abi_epoch);
    assert_eq!(parsed.staged_manifest_sha256, req.staged_manifest_sha256);
}

#[test]
fn malformed_restart_payload_dead_letters_immediately_and_does_not_head_block_valid_payload() {
    let driver = ScriptedJetStreamDriver::new();
    let session = JetStreamSession::from_scripted(driver.clone());
    let log = Log::default();
    let mut orchestrator = ReleaseOrchestrator::with_readiness_bound(
        ScriptedDeploy {
            log: log.clone(),
            ready: true,
            expected_bound: TEST_RESTART_BOUND,
        },
        ScriptedPointer { log: log.clone() },
        JetStreamDefectSink::new(&session),
        TEST_RESTART_BOUND,
    );

    // 9-field payload (missing `abi_epoch`) reproducing the live 2026-12-13 poison message.
    let poison_bytes = serde_json::to_vec(&serde_json::json!({
        "schema_version": 1,
        "event_id": "00000000-0000-4000-8000-000000000041",
        "kind": "release.service.restart_request@1",
        "service_role": "portal",
        "namespace": "mission-control",
        "deployment": "forge-portal",
        "from_version": null,
        "target_version": version(1),
        "staged_manifest_sha256": "ab".repeat(32),
    }))
    .unwrap();
    let valid_req = request("mcp", "mission-control", "forge-mcp", 3, 4);
    let valid_bytes = valid_payload_bytes(&valid_req);

    // Push poison delivery followed immediately by a valid restart delivery.
    driver.push_pull(Ok(Some(delivery_spec(
        "forge.orchestrator.restart.portal",
        poison_bytes.clone(),
        41,
        1,
    ))));
    driver.push_pull(Ok(Some(delivery_spec(
        "forge.orchestrator.restart.mcp",
        valid_bytes,
        42,
        1,
    ))));

    let now = 1_765_600_000u64;
    let report = consume_orchestrator_batch(
        &session,
        &mut orchestrator,
        None,
        &fast_batch_config(ORCHESTRATOR_MAX_DELIVER),
        now,
    )
    .unwrap();

    assert_eq!(report.pulled, 2);
    assert_eq!(
        driver.ack_actions(),
        vec![AckAction::Term, AckAction::DoubleAck],
        "poison payload must be terminated (+TERM) without retry and valid payload behind it acked"
    );
    assert_eq!(
        report.outcomes,
        vec![OrchestratorOutcome {
            service_role: "mcp".into(),
            settlement: Settlement::Activated {
                version: version(3),
            },
        }]
    );
    assert_eq!(
        orchestrator.activated_version("mcp"),
        Some(version(3).as_str())
    );
    assert_eq!(
        log.entries(),
        vec!["restart:forge-mcp", "watch:forge-mcp", "prune:mcp"]
    );

    // Operator lists durable dead-letter records stored in FORGE_DEFECTS.
    let listed = list_dead_letters(&session, 50).unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].defect_sequence, 1);
    let dlq = &listed[0].record;
    assert_eq!(dlq.schema_version, 1);
    assert_eq!(dlq.kind, ORCHESTRATOR_DLQ_KIND);
    assert_eq!(dlq.failed_tier, "release");
    assert_eq!(dlq.stream, ORCHESTRATOR_STREAM);
    assert_eq!(dlq.consumer, ORCHESTRATOR_CONSUMER);
    assert_eq!(dlq.subject, "forge.orchestrator.restart.portal");
    assert_eq!(dlq.stream_sequence, 41);
    assert_eq!(dlq.delivery_count, 1);
    assert_eq!(dlq.max_deliver, ORCHESTRATOR_MAX_DELIVER);
    assert_eq!(dlq.payload_sha256, payload_sha256_hex(&poison_bytes));
    assert_eq!(dlq.payload_bytes, poison_bytes.len());
    assert_eq!(
        dlq.failure_class,
        DeadLetterReasonKind::DeterministicValidation
    );
    assert!(
        dlq.failure_reason.contains("missing abi_epoch"),
        "unexpected failure reason: {}",
        dlq.failure_reason
    );
    assert_eq!(dlq.recorded_at_unix_secs, now);

    // Verify the underlying JetStream publication landed on FORGE_DEFECTS / forge.defects.release.dlq.
    let published = driver.published();
    assert_eq!(published.len(), 1);
    assert_eq!(published[0].stream, DEFECT_STREAM);
    assert_eq!(published[0].subject, ORCHESTRATOR_DLQ_SUBJECT);
    assert_eq!(
        parse_dead_letter_record(&published[0].payload).unwrap(),
        *dlq
    );

    // A subsequent batch with another valid restart payload also runs cleanly.
    let next_req = request("ci", "cicd", "forge-ci-planner", 4, 4);
    driver.push_pull(Ok(Some(delivery_spec(
        "forge.orchestrator.restart.ci",
        valid_payload_bytes(&next_req),
        43,
        1,
    ))));
    let second = consume_orchestrator_batch(
        &session,
        &mut orchestrator,
        None,
        &fast_batch_config(ORCHESTRATOR_MAX_DELIVER),
        now + 10,
    )
    .unwrap();
    assert_eq!(second.outcomes.len(), 1);
    assert_eq!(second.outcomes[0].service_role, "ci");
    assert_eq!(
        driver.ack_actions(),
        vec![AckAction::Term, AckAction::DoubleAck, AckAction::DoubleAck]
    );
}

#[test]
fn error_classification_distinguishes_deterministic_validation_from_transient_failures() {
    assert_eq!(
        classify_delivery_error(&K8sError::Validation("bad field count".into())),
        DeliveryFailureClass::Validation
    );
    assert_eq!(
        classify_delivery_error(&K8sError::Parse("invalid json".into())),
        DeliveryFailureClass::Validation
    );
    assert_eq!(
        classify_delivery_error(&K8sError::Admission("denied".into())),
        DeliveryFailureClass::Validation
    );
    assert_eq!(
        classify_delivery_error(&K8sError::ContractViolation(vec!["bad".into()])),
        DeliveryFailureClass::Validation
    );

    assert_eq!(
        classify_delivery_error(&K8sError::HttpProbe("kube-apiserver unavailable".into())),
        DeliveryFailureClass::Transient
    );
    assert_eq!(
        classify_delivery_error(&K8sError::Io("transient fs error".into())),
        DeliveryFailureClass::Transient
    );
    assert_eq!(
        classify_delivery_error(&K8sError::NotReady("broker timeout".into())),
        DeliveryFailureClass::Transient
    );

    let driver = ScriptedJetStreamDriver::new();
    let session = JetStreamSession::from_scripted(driver.clone());
    let log = Log::default();
    let mut orchestrator = ReleaseOrchestrator::with_readiness_bound(
        ScriptedDeploy {
            log: log.clone(),
            ready: true,
            expected_bound: TEST_RESTART_BOUND,
        },
        ScriptedPointer { log: log.clone() },
        JetStreamDefectSink::new(&session),
        TEST_RESTART_BOUND,
    );

    let mut forged = request("portal", "mission-control", "forge-portal", 2, 4);
    forged.deployment = "kube-system".into();
    let eleven_fields = serde_json::to_vec(&serde_json::json!({
        "schema_version": 1,
        "event_id": "00000000-0000-4000-8000-000000000099",
        "kind": "release.service.restart_request@1",
        "service_role": "portal",
        "namespace": "mission-control",
        "deployment": "forge-portal",
        "from_version": null,
        "target_version": version(1),
        "abi_epoch": 1,
        "staged_manifest_sha256": "ab".repeat(32),
        "extra_field": true,
    }))
    .unwrap();

    driver.push_pull(Ok(Some(delivery_spec(
        "forge.orchestrator.restart.portal",
        b"<<<not json>>>".to_vec(),
        10,
        1,
    ))));
    driver.push_pull(Ok(Some(delivery_spec(
        "forge.orchestrator.unexpected",
        valid_payload_bytes(&request("mcp", "mission-control", "forge-mcp", 2, 1)),
        11,
        1,
    ))));
    driver.push_pull(Ok(Some(delivery_spec(
        "forge.orchestrator.restart.portal",
        eleven_fields,
        12,
        1,
    ))));
    driver.push_pull(Ok(Some(delivery_spec(
        "forge.orchestrator.restart.portal",
        valid_payload_bytes(&forged),
        13,
        1,
    ))));

    let report = consume_orchestrator_batch(
        &session,
        &mut orchestrator,
        None,
        &fast_batch_config(ORCHESTRATOR_MAX_DELIVER),
        1_765_600_100,
    )
    .unwrap();
    assert_eq!(report.pulled, 4);
    assert!(
        log.entries().is_empty(),
        "no deploy calls on invalid inputs"
    );
    assert_eq!(
        driver.ack_actions(),
        vec![
            AckAction::Term,
            AckAction::Term,
            AckAction::Term,
            AckAction::Term,
        ]
    );
    let listed = list_dead_letters(&session, 50).unwrap();
    assert_eq!(listed.len(), 4);
    assert!(listed
        .iter()
        .all(|item| item.record.failure_class == DeadLetterReasonKind::DeterministicValidation));
    assert_eq!(
        listed
            .iter()
            .map(|item| item.record.stream_sequence)
            .collect::<Vec<_>>(),
        vec![10, 11, 12, 13]
    );
}

#[test]
fn transient_k8s_api_failure_retries_without_dead_lettering_then_succeeds_on_recovery() {
    let driver = ScriptedJetStreamDriver::new();
    let session = JetStreamSession::from_scripted(driver.clone());
    let log = Log::default();
    let fail_deployments = Arc::new(Mutex::new(BTreeMap::from([("forge-mcp".to_string(), 1)])));
    let mut orchestrator = ReleaseOrchestrator::with_readiness_bound(
        FlakyDeploy {
            log: log.clone(),
            expected_bound: TEST_RESTART_BOUND,
            fail_deployments: Arc::clone(&fail_deployments),
            error_message: "deployment restart failed: connection refused".into(),
        },
        ScriptedPointer { log: log.clone() },
        JetStreamDefectSink::new(&session),
        TEST_RESTART_BOUND,
    );

    let mcp_req = request("mcp", "mission-control", "forge-mcp", 3, 4);
    let mcp_bytes = valid_payload_bytes(&mcp_req);

    // Delivery 1: Kubernetes API unavailable -> Nak(retry_backoff), zero dead letters.
    driver.push_pull(Ok(Some(delivery_spec(
        "forge.orchestrator.restart.mcp",
        mcp_bytes.clone(),
        50,
        1,
    ))));
    let first = consume_orchestrator_batch(
        &session,
        &mut orchestrator,
        None,
        &fast_batch_config(ORCHESTRATOR_MAX_DELIVER),
        1_765_600_200,
    )
    .unwrap();
    assert_eq!(first.pulled, 1);
    assert!(first.outcomes.is_empty());
    assert!(matches!(
        first.dispositions.as_slice(),
        [DeliveryDisposition::Retried {
            stream_sequence: 50,
            delivery_count: 1,
            ..
        }]
    ));
    assert_eq!(
        driver.ack_actions(),
        vec![AckAction::Nak(Some(ORCHESTRATOR_RETRY_BACKOFF))]
    );
    assert!(
        list_dead_letters(&session, 50).unwrap().is_empty(),
        "first transient failure must NOT dead-letter"
    );
    assert!(
        !orchestrator.is_pending("mcp"),
        "failed transient delivery must not remain wedged in pending state"
    );

    // Delivery 2: Kubernetes API recovers -> activates and DoubleAcks, still 0 dead letters.
    driver.push_pull(Ok(Some(delivery_spec(
        "forge.orchestrator.restart.mcp",
        mcp_bytes,
        50,
        2,
    ))));
    let second = consume_orchestrator_batch(
        &session,
        &mut orchestrator,
        None,
        &fast_batch_config(ORCHESTRATOR_MAX_DELIVER),
        1_765_600_205,
    )
    .unwrap();
    assert_eq!(second.outcomes.len(), 1);
    assert_eq!(
        second.outcomes[0].settlement,
        Settlement::Activated {
            version: version(3),
        }
    );
    assert_eq!(
        driver.ack_actions(),
        vec![
            AckAction::Nak(Some(ORCHESTRATOR_RETRY_BACKOFF)),
            AckAction::DoubleAck,
        ]
    );
    assert!(list_dead_letters(&session, 50).unwrap().is_empty());
}

#[test]
fn transient_failure_exhausting_max_deliver_dead_letters_and_unblocks_subsequent_payload() {
    let driver = ScriptedJetStreamDriver::new();
    let session = JetStreamSession::from_scripted(driver.clone());
    let log = Log::default();
    let fail_deployments = Arc::new(Mutex::new(BTreeMap::from([("forge-mcp".to_string(), 10)])));
    let mut orchestrator = ReleaseOrchestrator::with_readiness_bound(
        FlakyDeploy {
            log: log.clone(),
            expected_bound: TEST_RESTART_BOUND,
            fail_deployments: Arc::clone(&fail_deployments),
            error_message: "deployment restart returned 503 Service Unavailable".into(),
        },
        ScriptedPointer { log: log.clone() },
        JetStreamDefectSink::new(&session),
        TEST_RESTART_BOUND,
    );

    let max_deliver = 3;
    let mcp_req = request("mcp", "mission-control", "forge-mcp", 5, 4);
    let mcp_bytes = valid_payload_bytes(&mcp_req);
    let portal_req = request("portal", "mission-control", "forge-portal", 5, 4);
    let portal_bytes = valid_payload_bytes(&portal_req);

    // Deliveries 1 and 2 retry without dead-lettering.
    for attempt in 1..max_deliver {
        driver.push_pull(Ok(Some(delivery_spec(
            "forge.orchestrator.restart.mcp",
            mcp_bytes.clone(),
            60,
            attempt,
        ))));
        let report = consume_orchestrator_batch(
            &session,
            &mut orchestrator,
            None,
            &fast_batch_config(max_deliver),
            1_765_600_300 + attempt as u64,
        )
        .unwrap();
        assert!(matches!(
            report.dispositions.as_slice(),
            [DeliveryDisposition::Retried { .. }]
        ));
        assert!(list_dead_letters(&session, 50).unwrap().is_empty());
    }

    // Delivery 3 (== max_deliver) followed by a healthy portal restart:
    // mcp dead-letters + terminates; portal activates + acks without head-blocking.
    driver.push_pull(Ok(Some(delivery_spec(
        "forge.orchestrator.restart.mcp",
        mcp_bytes.clone(),
        60,
        max_deliver,
    ))));
    driver.push_pull(Ok(Some(delivery_spec(
        "forge.orchestrator.restart.portal",
        portal_bytes,
        61,
        1,
    ))));
    let final_report = consume_orchestrator_batch(
        &session,
        &mut orchestrator,
        None,
        &fast_batch_config(max_deliver),
        1_765_600_310,
    )
    .unwrap();
    assert_eq!(final_report.pulled, 2);
    assert_eq!(
        final_report.outcomes,
        vec![OrchestratorOutcome {
            service_role: "portal".into(),
            settlement: Settlement::Activated {
                version: version(5),
            },
        }]
    );
    assert_eq!(
        driver.ack_actions(),
        vec![
            AckAction::Nak(Some(ORCHESTRATOR_RETRY_BACKOFF)),
            AckAction::Nak(Some(ORCHESTRATOR_RETRY_BACKOFF)),
            AckAction::Term,
            AckAction::DoubleAck,
        ]
    );
    let listed = list_dead_letters(&session, 50).unwrap();
    assert_eq!(listed.len(), 1);
    let dlq = &listed[0].record;
    assert_eq!(dlq.subject, "forge.orchestrator.restart.mcp");
    assert_eq!(dlq.stream_sequence, 60);
    assert_eq!(dlq.delivery_count, max_deliver);
    assert_eq!(dlq.max_deliver, max_deliver);
    assert_eq!(dlq.payload_sha256, payload_sha256_hex(&mcp_bytes));
    assert_eq!(dlq.failure_class, DeadLetterReasonKind::MaxDeliverExhausted);
    assert!(dlq.failure_reason.contains("503 Service Unavailable"));
    assert_eq!(dlq.recorded_at_unix_secs, 1_765_600_310);
}

#[test]
fn dlq_publish_failure_retries_without_terminating_until_durable() {
    let driver = ScriptedJetStreamDriver::new();
    let session = JetStreamSession::from_scripted(driver.clone());
    let log = Log::default();
    let mut orchestrator = ReleaseOrchestrator::with_readiness_bound(
        ScriptedDeploy {
            log: log.clone(),
            ready: true,
            expected_bound: TEST_RESTART_BOUND,
        },
        ScriptedPointer { log },
        JetStreamDefectSink::new(&session),
        TEST_RESTART_BOUND,
    );

    let poison = b"{}".to_vec();
    driver.set_publish_error(Some(forge_clients::jetstream::JetStreamError::from_test(
        "defects stream unreachable",
    )));
    driver.push_pull(Ok(Some(delivery_spec(
        "forge.orchestrator.restart.portal",
        poison.clone(),
        77,
        1,
    ))));
    let first = consume_orchestrator_batch(
        &session,
        &mut orchestrator,
        None,
        &fast_batch_config(ORCHESTRATOR_MAX_DELIVER),
        1_765_600_400,
    )
    .unwrap();
    assert!(matches!(
        first.dispositions.as_slice(),
        [DeliveryDisposition::Retried { .. }]
    ));
    assert_eq!(
        driver.ack_actions(),
        vec![AckAction::Nak(Some(ORCHESTRATOR_RETRY_BACKOFF))],
        "must not +TERM before dead-letter record is durably persisted"
    );

    // Once FORGE_DEFECTS recovers, redelivery persists the record and sends +TERM.
    driver.set_publish_error(None);
    driver.push_pull(Ok(Some(delivery_spec(
        "forge.orchestrator.restart.portal",
        poison,
        77,
        2,
    ))));
    let second = consume_orchestrator_batch(
        &session,
        &mut orchestrator,
        None,
        &fast_batch_config(ORCHESTRATOR_MAX_DELIVER),
        1_765_600_405,
    )
    .unwrap();
    assert!(matches!(
        second.dispositions.as_slice(),
        [DeliveryDisposition::DeadLettered(_)]
    ));
    assert_eq!(
        driver.ack_actions(),
        vec![
            AckAction::Nak(Some(ORCHESTRATOR_RETRY_BACKOFF)),
            AckAction::Term,
        ]
    );
    assert_eq!(list_dead_letters(&session, 50).unwrap().len(), 1);
}

#[test]
fn boot_consumer_policy_parses_bounds_upgrades_unbounded_and_degrades_gracefully() {
    assert_eq!(parse_max_deliver(None), ORCHESTRATOR_MAX_DELIVER);
    assert_eq!(parse_max_deliver(Some("")), ORCHESTRATOR_MAX_DELIVER);
    assert_eq!(parse_max_deliver(Some("0")), ORCHESTRATOR_MAX_DELIVER);
    assert_eq!(parse_max_deliver(Some("1")), ORCHESTRATOR_MAX_DELIVER);
    assert_eq!(parse_max_deliver(Some("101")), ORCHESTRATOR_MAX_DELIVER);
    assert_eq!(parse_max_deliver(Some("abc")), ORCHESTRATOR_MAX_DELIVER);
    assert_eq!(parse_max_deliver(Some(" 3 ")), 3);
    assert_eq!(parse_max_deliver(Some("10")), 10);

    // Broker consumer starts unbounded (-1): boot upgrades it in place.
    let driver = ScriptedJetStreamDriver::new();
    let session = JetStreamSession::from_scripted(driver.clone());
    driver.seed_consumer(
        ORCHESTRATOR_STREAM,
        ORCHESTRATOR_CONSUMER,
        "forge.orchestrator.restart.>",
        -1,
        1,
    );
    let report = ensure_orchestrator_consumer_policy(&session, ORCHESTRATOR_MAX_DELIVER);
    assert!(report.broker_enforced);
    assert_eq!(report.effective_max_deliver, ORCHESTRATOR_MAX_DELIVER);
    assert!(report.warning.is_none());
    assert_eq!(
        driver.consumer_max_deliver(ORCHESTRATOR_STREAM, ORCHESTRATOR_CONSUMER),
        Some(ORCHESTRATOR_MAX_DELIVER)
    );

    // Broker has stricter bound (3) than local (5) -> adopts stricter bound 3.
    driver.seed_consumer(
        ORCHESTRATOR_STREAM,
        ORCHESTRATOR_CONSUMER,
        "forge.orchestrator.restart.>",
        3,
        0,
    );
    let stricter = ensure_orchestrator_consumer_policy(&session, ORCHESTRATOR_MAX_DELIVER);
    assert!(stricter.broker_enforced);
    assert_eq!(stricter.effective_max_deliver, 3);
    assert!(stricter.warning.is_none());

    // Least-privilege principal cannot update unbounded consumer -> warns non-fatally and enforces locally.
    driver.seed_consumer(
        ORCHESTRATOR_STREAM,
        ORCHESTRATOR_CONSUMER,
        "forge.orchestrator.restart.>",
        -1,
        0,
    );
    driver.set_update_consumer_error(Some(forge_clients::jetstream::JetStreamError::from_test(
        "permission violation",
    )));
    let degraded = ensure_orchestrator_consumer_policy(&session, ORCHESTRATOR_MAX_DELIVER);
    assert!(!degraded.broker_enforced);
    assert_eq!(degraded.effective_max_deliver, ORCHESTRATOR_MAX_DELIVER);
    assert!(degraded.warning.is_some());
}

#[test]
fn jetstream_operator_dlq_list_validates_limit_and_resolves_broker_records() {
    use crate::jetstream::{list_orchestrator_dlq, DlqListRequest};
    use crate::port::{K3sRequest, K3sResponse};

    struct FakeK3s;
    impl IoClient for FakeK3s {
        type Request = K3sRequest;
        type Response = K3sResponse;
        type Error = K8sError;

        fn execute(&self, request: K3sRequest) -> Result<K3sResponse, K8sError> {
            match request {
                K3sRequest::KubectlGet { .. } => Ok(K3sResponse {
                    exit_code: 0,
                    stdout: serde_json::to_vec(&serde_json::json!({
                        "metadata": {
                            "name": "forge-jetstream",
                            "namespace": "cicd",
                            "annotations": { "meta.helm.sh/release-name": "forge-jetstream" }
                        },
                        "spec": {
                            "selector": { "app.kubernetes.io/name": "forge-jetstream" },
                            "type": "ClusterIP",
                            "clusterIP": "10.43.103.113",
                            "ports": [{ "port": 4222 }]
                        }
                    }))
                    .unwrap(),
                    stderr: String::new(),
                }),
                K3sRequest::ReadJetStreamAdmin => Ok(K3sResponse {
                    exit_code: 0,
                    stdout: serde_json::to_vec(&serde_json::json!({
                        "username": "admin",
                        "password": "a".repeat(32)
                    }))
                    .unwrap(),
                    stderr: String::new(),
                }),
                other => Err(K8sError::Validation(format!("unexpected {other:?}"))),
            }
        }
    }

    struct FakeReader {
        observed_limit: Arc<Mutex<Option<usize>>>,
    }
    impl IoClient for FakeReader {
        type Request = DlqListRequest;
        type Response = Vec<super::ListedDeadLetter>;
        type Error = K8sError;

        fn execute(&self, request: DlqListRequest) -> Result<Self::Response, K8sError> {
            assert_eq!(request.endpoint, "nats://10.43.103.113:4222");
            assert_eq!(request.credentials.username, "admin");
            *self.observed_limit.lock().unwrap() = Some(request.limit);
            Ok(vec![super::ListedDeadLetter {
                defect_sequence: 7,
                record: super::OrchestratorDeadLetter {
                    schema_version: 1,
                    kind: ORCHESTRATOR_DLQ_KIND.into(),
                    failed_tier: "release".into(),
                    stream: ORCHESTRATOR_STREAM.into(),
                    consumer: ORCHESTRATOR_CONSUMER.into(),
                    subject: "forge.orchestrator.restart.portal".into(),
                    stream_sequence: 41,
                    delivery_count: 1,
                    max_deliver: ORCHESTRATOR_MAX_DELIVER,
                    payload_sha256: "ab".repeat(32),
                    payload_bytes: 128,
                    failure_class: DeadLetterReasonKind::DeterministicValidation,
                    failure_reason: "k8s validation error: restart payload must have 10 fields"
                        .into(),
                    recorded_at_unix_secs: 1_765_600_000,
                },
            }])
        }
    }

    let observed_limit = Arc::new(Mutex::new(None));
    let reader = FakeReader {
        observed_limit: Arc::clone(&observed_limit),
    };
    assert!(list_orchestrator_dlq(&FakeK3s, &reader, 0).is_err());
    assert!(list_orchestrator_dlq(&FakeK3s, &reader, 257).is_err());
    let listed = list_orchestrator_dlq(&FakeK3s, &reader, 25).unwrap();
    assert_eq!(*observed_limit.lock().unwrap(), Some(25));
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].defect_sequence, 7);
    assert_eq!(listed[0].record.stream_sequence, 41);
}

#[test]
fn normal_delivery_cannot_drive_without_the_kernel_claim() {
    let driver = ScriptedJetStreamDriver::new();
    let session = JetStreamSession::from_scripted(driver.clone());
    let log = Log::default();
    let mut orchestrator = ReleaseOrchestrator::with_readiness_bound(
        ScriptedDeploy {
            log: log.clone(),
            ready: true,
            expected_bound: TEST_RESTART_BOUND,
        },
        ScriptedPointer { log: log.clone() },
        JetStreamDefectSink::new(&session),
        TEST_RESTART_BOUND,
    );
    let request = request("mcp", "mission-control", "forge-mcp", 3, 4);
    driver.push_pull(Ok(Some(delivery_spec(
        "forge.orchestrator.restart.mcp",
        valid_payload_bytes(&request),
        1,
        1,
    ))));
    let recovery = super::RestartRecovery::new(&session, Duration::from_millis(100));
    let report = super::consume_orchestrator_batch(
        &session,
        &mut orchestrator,
        &recovery,
        &fast_batch_config(ORCHESTRATOR_MAX_DELIVER),
        1,
    )
    .unwrap();
    assert!(matches!(
        report.dispositions.as_slice(),
        [DeliveryDisposition::Retried { .. }]
    ));
    assert!(report.outcomes.is_empty());
    assert!(log.entries().is_empty());
}

// ---- Boot recovery: poison-record handling (D6-BOOT-RECOVERY-POISON-FIX) ----

type ScriptedRecord = (String, i64, serde_json::Map<String, serde_json::Value>);

fn scripted_record(request: &RestartRequest, epoch: i64) -> ScriptedRecord {
    let input = serde_json::json!({
        "service_role": request.service_role,
        "namespace": request.namespace,
        "deployment": request.deployment,
        "from_version": request.from_version,
        "target_version": request.target_version,
        "abi_epoch": request.abi_epoch,
        "staged_manifest_sha256": request.staged_manifest_sha256,
    });
    (
        request.event_id.clone(),
        epoch,
        input.as_object().unwrap().clone(),
    )
}

struct FakeRecoveryPort {
    records: Vec<ScriptedRecord>,
    calls: Arc<Mutex<Vec<String>>>,
}

impl FakeRecoveryPort {
    fn new(records: Vec<ScriptedRecord>) -> Self {
        Self {
            records,
            calls: Arc::new(Mutex::new(Vec::new())),
        }
    }

    fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }
}

impl RecoveryPort for FakeRecoveryPort {
    fn call(&self, request: RecoveryRequest<'_>) -> Result<RecoveryResponse, K8sError> {
        match request {
            RecoveryRequest::Enumerate { after } => {
                self.calls.lock().unwrap().push("enumerate".into());
                let records = if after.is_none() {
                    self.records
                        .iter()
                        .map(|(event_id, epoch, input)| RecoveryRecord {
                            event_id: event_id.clone(),
                            epoch: *epoch,
                            input: input.clone(),
                        })
                        .collect()
                } else {
                    Vec::new()
                };
                Ok(RecoveryResponse::Records { records })
            }
            RecoveryRequest::Claim { event_id, .. } => {
                self.calls.lock().unwrap().push(format!("claim:{event_id}"));
                let (id, epoch, input) = self
                    .records
                    .iter()
                    .find(|(id, _, _)| id == event_id)
                    .ok_or_else(|| K8sError::NotReady("unknown claim".into()))?;
                let claim = serde_json::from_value::<RecoveryClaim>(serde_json::json!({
                    "event_id": id,
                    "epoch": epoch,
                    "token": "00000000-0000-4000-8000-0000000000aa",
                }))
                .map_err(|error| K8sError::Parse(error.to_string()))?;
                Ok(RecoveryResponse::Claimed {
                    claim,
                    input: input.clone(),
                })
            }
            RecoveryRequest::Transition { claim, outcome } => {
                let outcome = match outcome {
                    RecoveryOutcome::Completed => "completed",
                    RecoveryOutcome::Failed => "failed",
                    RecoveryOutcome::Retry => "retry",
                };
                self.calls
                    .lock()
                    .unwrap()
                    .push(format!("transition:{}:{outcome}", claim.event_id));
                Ok(RecoveryResponse::Transitioned)
            }
        }
    }
}

struct RecoveryPointer {
    log: Log,
    absent: BTreeSet<String>,
    transient: BTreeSet<String>,
}

impl IoClient for RecoveryPointer {
    type Request = PointerRequest;
    type Response = PointerResponse;
    type Error = K8sError;

    fn execute(&self, request: PointerRequest) -> Result<PointerResponse, K8sError> {
        match request {
            PointerRequest::EnsureLatest {
                role,
                target_version,
            } => {
                if self.absent.contains(&target_version) {
                    return Err(K8sError::Validation(
                        "target owned release is absent".into(),
                    ));
                }
                if self.transient.contains(&target_version) {
                    return Err(K8sError::Io("owned storage unavailable".into()));
                }
                self.log.push(format!("ensure:{role}:{target_version}"));
                Ok(PointerResponse::LatestEnsured)
            }
            PointerRequest::RevertLatestToPrevious { .. } => Ok(PointerResponse::Reverted {
                previous_version: version(1),
            }),
            PointerRequest::PruneExcept { .. } => Ok(PointerResponse::Pruned {
                removed: Vec::new(),
            }),
        }
    }
}

fn recovery_orchestrator<'a>(
    pointer: RecoveryPointer,
    log: Log,
    session: &'a JetStreamSession,
) -> ReleaseOrchestrator<ScriptedDeploy, RecoveryPointer, JetStreamDefectSink<'a>> {
    ReleaseOrchestrator::with_readiness_bound(
        ScriptedDeploy {
            log,
            ready: true,
            expected_bound: TEST_RESTART_BOUND,
        },
        pointer,
        JetStreamDefectSink::new(session),
        TEST_RESTART_BOUND,
    )
}

#[test]
fn boot_recovery_terminalizes_an_absent_target_and_continues() {
    let log = Log::default();
    let mut relay = request("event-relay", "cicd", "forge-event-relay", 9, 12);
    relay.event_id = "00000000-0000-4000-8000-000000000101".into();
    let mut ci = request("ci", "cicd", "forge-ci-planner", 9, 12);
    ci.event_id = "00000000-0000-4000-8000-000000000102".into();
    // Relay's target stays version(9) (pruned from its owned root); ci gets a
    // distinct, present target so the wave can proceed past the poison record.
    ci.target_version = version(10);
    let port = FakeRecoveryPort::new(vec![scripted_record(&relay, 1), scripted_record(&ci, 1)]);
    let pointer = RecoveryPointer {
        log: log.clone(),
        absent: BTreeSet::from([version(9)]),
        transient: BTreeSet::new(),
    };
    let driver = ScriptedJetStreamDriver::new();
    let session = JetStreamSession::from_scripted(driver);
    let mut orchestrator = recovery_orchestrator(pointer, log.clone(), &session);
    orchestrator.recover_on_boot_impl(&port, |_| {}).unwrap();
    let calls = port.calls();
    assert!(
        calls.contains(&format!("transition:{}:failed", relay.event_id)),
        "absent target must terminalize as failed: {calls:?}"
    );
    assert!(
        calls.contains(&format!("transition:{}:completed", ci.event_id)),
        "the surviving record must still activate: {calls:?}"
    );
    assert!(
        log.entries()
            .iter()
            .any(|entry| entry == &format!("ensure:ci:{}", version(10))),
        "ci pointer must be ensured after the poison record: {:?}",
        log.entries()
    );
}

#[test]
fn boot_recovery_terminalizes_superseded_records_without_processing_them() {
    let log = Log::default();
    let mut stale = request("event-relay", "cicd", "forge-event-relay", 5, 12);
    stale.event_id = "00000000-0000-4000-8000-000000000201".into();
    let mut current = request("event-relay", "cicd", "forge-event-relay", 9, 12);
    current.event_id = "00000000-0000-4000-8000-000000000202".into();
    let port = FakeRecoveryPort::new(vec![
        scripted_record(&stale, 1),
        scripted_record(&current, 1),
    ]);
    let pointer = RecoveryPointer {
        log: log.clone(),
        absent: BTreeSet::new(),
        transient: BTreeSet::new(),
    };
    let driver = ScriptedJetStreamDriver::new();
    let session = JetStreamSession::from_scripted(driver);
    let mut orchestrator = recovery_orchestrator(pointer, log.clone(), &session);
    orchestrator.recover_on_boot_impl(&port, |_| {}).unwrap();
    let calls = port.calls();
    let stale_failed = calls
        .iter()
        .position(|call| call == &format!("transition:{}:failed", stale.event_id))
        .expect("superseded record must be terminalized");
    let current_claim = calls
        .iter()
        .position(|call| call == &format!("claim:{}", current.event_id))
        .expect("current record must be claimed for processing");
    assert!(
        stale_failed < current_claim,
        "triage settles the stale record before the wave runs: {calls:?}"
    );
    assert!(
        calls.contains(&format!("transition:{}:completed", current.event_id)),
        "the newest record must activate: {calls:?}"
    );
    assert!(
        !log.entries()
            .iter()
            .any(|entry| entry.contains(&version(5))),
        "the superseded target must never reach the pointer: {:?}",
        log.entries()
    );
}

#[test]
fn boot_recovery_still_fails_closed_on_a_transient_error() {
    let log = Log::default();
    let mut relay = request("event-relay", "cicd", "forge-event-relay", 9, 12);
    relay.event_id = "00000000-0000-4000-8000-000000000301".into();
    let port = FakeRecoveryPort::new(vec![scripted_record(&relay, 1)]);
    let pointer = RecoveryPointer {
        log: log.clone(),
        absent: BTreeSet::new(),
        transient: BTreeSet::from([version(9)]),
    };
    let driver = ScriptedJetStreamDriver::new();
    let session = JetStreamSession::from_scripted(driver);
    let mut orchestrator = recovery_orchestrator(pointer, log, &session);
    let err = orchestrator.recover_on_boot_impl(&port, |_| {}).unwrap_err();
    assert!(
        matches!(err, K8sError::Io(_)),
        "transient failure must exhaust boot retries: {err:?}"
    );
    let calls = port.calls();
    assert!(
        calls.contains(&format!("transition:{}:retry", relay.event_id)),
        "transient failure must transition as retry: {calls:?}"
    );
    assert!(
        !calls.iter().any(|call| call.ends_with(":failed")),
        "transient failure must never terminalize: {calls:?}"
    );
}

#[test]
fn filesystem_pointer_reports_an_absent_target_as_validation() {
    let fs = FsService::from_io(MemoryFsClient::new());
    let root = PathBuf::from("/owned/ci");
    fs.execute(FsRequest::CreateDirAll(
        root.join("versions").join(version(8)),
    ))
    .unwrap();
    let pointer = FsOwnedPointer::new(fs, BTreeMap::from([("ci".to_string(), root)]));
    let err = pointer
        .execute(PointerRequest::EnsureLatest {
            role: "ci".into(),
            target_version: version(5),
        })
        .unwrap_err();
    assert!(
        matches!(err, K8sError::Validation(_)),
        "an absent owned target must be a deterministic validation error: {err:?}"
    );
    assert_eq!(
        classify_delivery_error(&err),
        DeliveryFailureClass::Validation
    );
}
