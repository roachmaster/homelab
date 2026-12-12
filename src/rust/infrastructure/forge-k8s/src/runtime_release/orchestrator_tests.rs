use super::{
    parse_restart_payload, validate_request, DefectRecord, DeployRequest, DeployResponse,
    FsOwnedPointer, OrchestratorOutcome, PointerRequest, PointerResponse, ReleaseOrchestrator,
    RestartRequest, Settlement, RELEASE_RESTART_BOUND,
};
use crate::error::K8sError;
use forge_clients::fs::{FsOps, FsRequest, FsResponse, FsService, MemoryFsClient};
use forge_core::io_client::IoClient;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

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
                assert_eq!(bound, RELEASE_RESTART_BOUND);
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
    let orchestrator = ReleaseOrchestrator::new(
        ScriptedDeploy {
            log: log.clone(),
            ready,
        },
        ScriptedPointer { log: log.clone() },
        ScriptedDefects {
            log: log.clone(),
            records: Arc::clone(&defects),
        },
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
