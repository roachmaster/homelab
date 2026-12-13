//! Capability-voiced BDD for release restart ordering, the readiness watch, and rollback.

use forge_core::io_client::IoClient;
use forge_k8s::error::K8sError;
use forge_k8s::runtime_release::orchestrator::{
    DefectRecord, DeployRequest, DeployResponse, OrchestratorOutcome, PointerRequest,
    PointerResponse, ReleaseOrchestrator, RestartRequest, Settlement, RELEASE_RESTART_BOUND,
};
use forge_scene::bdd::{ensure, verify_scenarios, Steps};
use std::sync::{Arc, Mutex};

fn version(seq: u64) -> String {
    format!("{seq:06}-abcdef01")
}

struct ScriptedDeploy {
    ready: bool,
    calls: Arc<Mutex<Vec<String>>>,
}

impl IoClient for ScriptedDeploy {
    type Request = DeployRequest;
    type Response = DeployResponse;
    type Error = K8sError;

    fn execute(&self, request: DeployRequest) -> Result<DeployResponse, K8sError> {
        match request {
            DeployRequest::Restart { deployment, .. } => {
                self.calls
                    .lock()
                    .expect("calls")
                    .push(format!("restart:{deployment}"));
                Ok(DeployResponse::Restarted)
            }
            DeployRequest::WatchReadiness {
                deployment, bound, ..
            } => {
                self.calls
                    .lock()
                    .expect("calls")
                    .push(format!("watch:{deployment}:{}", bound.as_secs()));
                ensure_bound(bound)?;
                Ok(DeployResponse::Readiness {
                    ready: self.ready,
                    startup_log: if self.ready {
                        "1/1 Ready".into()
                    } else {
                        "readiness probe timed out".into()
                    },
                })
            }
        }
    }
}

fn ensure_bound(bound: std::time::Duration) -> Result<(), K8sError> {
    if bound == RELEASE_RESTART_BOUND {
        Ok(())
    } else {
        Err(K8sError::Validation(
            "readiness watch ignored the restart bound".into(),
        ))
    }
}

struct ScriptedPointer {
    calls: Arc<Mutex<Vec<String>>>,
}

impl IoClient for ScriptedPointer {
    type Request = PointerRequest;
    type Response = PointerResponse;
    type Error = K8sError;

    fn execute(&self, request: PointerRequest) -> Result<PointerResponse, K8sError> {
        match request {
            PointerRequest::RevertLatestToPrevious { role } => {
                self.calls
                    .lock()
                    .expect("calls")
                    .push(format!("revert:{role}"));
                Ok(PointerResponse::Reverted {
                    previous_version: version(1),
                })
            }
            PointerRequest::EnsureLatest {
                role,
                target_version,
            } => {
                self.calls
                    .lock()
                    .expect("calls")
                    .push(format!("ensure:{role}:{target_version}"));
                Ok(PointerResponse::LatestEnsured)
            }
            PointerRequest::PruneExcept { role, .. } => {
                self.calls
                    .lock()
                    .expect("calls")
                    .push(format!("prune:{role}"));
                Ok(PointerResponse::Pruned {
                    removed: Vec::new(),
                })
            }
        }
    }
}

struct ScriptedDefects {
    records: Arc<Mutex<Vec<DefectRecord>>>,
}

impl IoClient for ScriptedDefects {
    type Request = DefectRecord;
    type Response = ();
    type Error = K8sError;

    fn execute(&self, request: DefectRecord) -> Result<(), K8sError> {
        self.records.lock().expect("defects").push(request);
        Ok(())
    }
}

struct World {
    ready: bool,
    calls: Arc<Mutex<Vec<String>>>,
    defects: Arc<Mutex<Vec<DefectRecord>>>,
    outcomes: Vec<OrchestratorOutcome>,
    error: Option<String>,
}

impl Default for World {
    fn default() -> Self {
        Self {
            ready: true,
            calls: Arc::new(Mutex::new(Vec::new())),
            defects: Arc::new(Mutex::new(Vec::new())),
            outcomes: Vec::new(),
            error: None,
        }
    }
}

impl World {
    fn drive(&mut self, requests: Vec<RestartRequest>) {
        let mut orchestrator = ReleaseOrchestrator::new(
            ScriptedDeploy {
                ready: self.ready,
                calls: Arc::clone(&self.calls),
            },
            ScriptedPointer {
                calls: Arc::clone(&self.calls),
            },
            ScriptedDefects {
                records: Arc::clone(&self.defects),
            },
        );
        match orchestrator.drive(requests) {
            Ok(outcomes) => self.outcomes = outcomes,
            Err(err) => self.error = Some(err.to_string()),
        }
    }
}

fn pg() -> RestartRequest {
    let mut request = base("pg-proxy", "database", "forge-pg-proxy", 2, "0001");
    request.from_version = Some(version(1));
    request
}

fn relay() -> RestartRequest {
    base("event-relay", "cicd", "forge-event-relay", 2, "0002")
}

fn portal() -> RestartRequest {
    base("portal", "mission-control", "forge-portal", 2, "0003")
}

fn base(role: &str, namespace: &str, deployment: &str, seq: u64, tag: &str) -> RestartRequest {
    RestartRequest {
        event_id: format!("00000000-0000-4000-8000-{tag}00000000"),
        service_role: role.into(),
        namespace: namespace.into(),
        deployment: deployment.into(),
        from_version: Some(version(1)),
        target_version: version(seq),
        abi_epoch: 4,
        staged_manifest_sha256: "cd".repeat(32),
    }
}

#[test]
fn release_orchestrator_orders_restarts_watches_readiness_and_rolls_back() {
    let steps = Steps::<World>::new()
        .given(
            "the release orchestrator can hold restart requests until each prerequisite service is ready",
            |world, _| {
                world.ready = true;
                Ok(())
            },
        )
        .when(
            "restart requests for pg-proxy, event-relay, and portal arrive in one wave",
            |world, _| {
                world.drive(vec![portal(), relay(), pg()]);
                Ok(())
            },
        )
        .then(
            "the deployments restart in dependency order and each readiness watch passes before the next service boots",
            |world, _| {
                ensure(world.error.is_none(), world.error.clone().unwrap_or_default())?;
                let calls = world.calls.lock().expect("calls").clone();
                ensure(
                    calls
                        == vec![
                            "ensure:pg-proxy:000002-abcdef01".to_string(),
                            "restart:forge-pg-proxy".to_string(),
                            format!("watch:forge-pg-proxy:{}", RELEASE_RESTART_BOUND.as_secs()),
                            "prune:pg-proxy".to_string(),
                            "ensure:event-relay:000002-abcdef01".to_string(),
                            "restart:forge-event-relay".to_string(),
                            format!("watch:forge-event-relay:{}", RELEASE_RESTART_BOUND.as_secs()),
                            "prune:event-relay".to_string(),
                            "ensure:portal:000002-abcdef01".to_string(),
                            "restart:forge-portal".to_string(),
                            format!("watch:forge-portal:{}", RELEASE_RESTART_BOUND.as_secs()),
                            "prune:portal".to_string(),
                        ],
                    format!("unexpected restart order: {calls:?}"),
                )?;
                ensure(
                    world.outcomes.iter().all(|outcome| {
                        matches!(outcome.settlement, Settlement::Activated { .. })
                    }),
                    "a dependency did not activate",
                )
            },
        )
        .given(
            "the release orchestrator can watch a deployment readiness probe within its restart bound",
            |world, _| {
                world.ready = true;
                world.calls.lock().expect("calls").clear();
                world.defects.lock().expect("defects").clear();
                Ok(())
            },
        )
        .when(
            "a single service restart request becomes ready inside the bound",
            |world, _| {
                world.drive(vec![pg()]);
                Ok(())
            },
        )
        .then(
            "the service is activated on the requested version and no defect or rollback is recorded",
            |world, _| {
                ensure(world.error.is_none(), world.error.clone().unwrap_or_default())?;
                ensure(
                    world.outcomes
                        == vec![OrchestratorOutcome {
                            service_role: "pg-proxy".into(),
                            settlement: Settlement::Activated {
                                version: version(2),
                            },
                        }],
                    "pg-proxy did not activate on the requested version",
                )?;
                let calls = world.calls.lock().expect("calls").clone();
                ensure(
                    !calls.iter().any(|call| call.starts_with("revert:"))
                        && world.defects.lock().expect("defects").is_empty(),
                    "readiness success reverted the slice or filed a defect",
                )
            },
        )
        .given(
            "the release orchestrator can revert an owned slice when a new pod fails its readiness probe",
            |world, _| {
                world.ready = false;
                world.calls.lock().expect("calls").clear();
                world.defects.lock().expect("defects").clear();
                Ok(())
            },
        )
        .when(
            "a service restart request exceeds the readiness bound",
            |world, _| {
                world.drive(vec![pg()]);
                Ok(())
            },
        )
        .then(
            "latest points at the previous version within the bound and one release defect is filed",
            |world, _| {
                ensure(world.error.is_none(), world.error.clone().unwrap_or_default())?;
                ensure(
                    world.outcomes
                        == vec![OrchestratorOutcome {
                            service_role: "pg-proxy".into(),
                            settlement: Settlement::RolledBack {
                                previous_version: Some(version(1)),
                            },
                        }],
                    "startup failure did not roll back to the previous slice",
                )?;
                let calls = world.calls.lock().expect("calls").clone();
                let revert = calls.iter().position(|call| call == "revert:pg-proxy");
                ensure(revert.is_some(), "latest was not reverted")?;
                let defects = world.defects.lock().expect("defects").clone();
                ensure(defects.len() == 1, "expected one release defect")?;
                ensure(
                    defects[0].stream == "FORGE_DEFECTS"
                        && defects[0].subject == "forge.defects.release.pg-proxy",
                    "defect was not filed on FORGE_DEFECTS",
                )?;
                let body: serde_json::Value = serde_json::from_slice(&defects[0].payload)
                    .map_err(|err| err.to_string())?;
                ensure(
                    body["failed_tier"] == "release" && body["reverted"] == true,
                    "defect did not record the release rollback",
                )?;
                ensure(
                    calls.iter().any(|call| {
                        call == &format!("watch:forge-pg-proxy:{}", RELEASE_RESTART_BOUND.as_secs())
                    }),
                    "readiness was not watched inside the restart bound",
                )
            },
        );
    assert_eq!(
        verify_scenarios(
            include_str!("../../features/release_pvc_orchestrator.feature"),
            &steps,
            &[
                "Dependency order drains and boots services from the owned latest slice",
                "Readiness watch settles an activated service without reverting the owned slice",
                "Startup failure reverts the owned latest pointer and files a release defect",
            ],
        )
        .expect("orchestrator feature")
        .scenarios,
        3
    );
}
