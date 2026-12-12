use super::{
    parse_readiness_bound, parse_restart_payload, validate_request, DefectRecord, DeployRequest,
    DeployResponse, FsOwnedPointer, OrchestratorOutcome, PointerRequest, PointerResponse,
    ReleaseOrchestrator, RestartRequest, Settlement, ORCHESTRATOR_READY_TIMEOUT_ENV,
    RELEASE_RESTART_BOUND,
};
use crate::error::K8sError;
use forge_clients::fs::{
    FsConfig, FsOps, FsRequest, FsResponse, FsService, MemoryFsClient, SystemFsClient,
};
use forge_core::io_client::IoClient;
use std::collections::BTreeMap;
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
