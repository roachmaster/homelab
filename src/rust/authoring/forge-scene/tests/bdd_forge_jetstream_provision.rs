use forge_clients::fs::{FsService, MemoryFsClient};
use forge_clients::jetstream::{ConfigureReport, ConfigureRequest, JetStreamError};
use forge_core::io_client::IoClient;
use forge_k8s::error::K8sError;
use forge_k8s::jetstream::{configure, Report, NAMESPACE};
use forge_k8s::port::{K3sRequest, K3sResponse};
use forge_scene::bdd::{ensure, verify, Steps};
use serde_json::json;
use std::{cell::RefCell, path::Path};

const DECLARATION: &str = include_str!(
    "../../../../resources/deploy/k8s/environments/mission-control/forge-jetstream-streams.yaml"
);

#[derive(Default)]
struct Kubernetes {
    calls: RefCell<Vec<K3sRequest>>,
    public: bool,
}

impl IoClient for Kubernetes {
    type Request = K3sRequest;
    type Response = K3sResponse;
    type Error = K8sError;

    fn execute(&self, request: K3sRequest) -> Result<K3sResponse, K8sError> {
        self.calls.borrow_mut().push(request.clone());
        let output = match request {
            K3sRequest::KubectlGet {
                resource,
                namespace,
                ..
            } if resource == "service/forge-jetstream"
                && namespace.as_deref() == Some(NAMESPACE) =>
            {
                json!({
                    "metadata": {
                        "name": "forge-jetstream",
                        "namespace": "cicd",
                        "annotations": {"meta.helm.sh/release-name": "forge-jetstream"}
                    },
                    "spec": {
                        "type": if self.public {"NodePort"} else {"ClusterIP"},
                        "clusterIP": "10.43.4.9",
                        "selector": {"app.kubernetes.io/name": "forge-jetstream"},
                        "ports": [{"port": 4222}]
                    }
                })
            }
            K3sRequest::ReadJetStreamAdmin => {
                json!({"username": "admin", "password": "fixture-password-only-000000000000"})
            }
            _ => return Err(K8sError::Io("unexpected Kubernetes operation".into())),
        };
        Ok(K3sResponse {
            exit_code: 0,
            stdout: output.to_string().into_bytes(),
            stderr: String::new(),
        })
    }
}

#[derive(Default)]
struct Broker(RefCell<Vec<ConfigureRequest>>);

impl IoClient for Broker {
    type Request = ConfigureRequest;
    type Response = ConfigureReport;
    type Error = JetStreamError;

    fn execute(&self, request: ConfigureRequest) -> Result<ConfigureReport, JetStreamError> {
        let report = ConfigureReport {
            task_consumers: request.topology.task_pools.len(),
            release_consumers: request.topology.release_consumers.len(),
            workspace_consumers: request.topology.workspace_consumers.len(),
        };
        self.0.borrow_mut().push(request);
        Ok(report)
    }
}

#[derive(Default)]
struct World {
    kubernetes: Kubernetes,
    broker: Broker,
    result: Option<Result<Report, K8sError>>,
}

impl World {
    fn configure(&mut self, declaration: &str) {
        let fs = MemoryFsClient::new();
        fs.seed_file("/streams.yaml", declaration.as_bytes());
        self.result = Some(configure(
            &FsService::from_io(fs),
            &self.kubernetes,
            &self.broker,
            Path::new("/streams.yaml"),
        ));
    }
}

#[test]
fn jetstream_provisioning_uses_scoped_ports() {
    let steps = Steps::<World>::new()
        .given("Forge can resolve the broker from Kubernetes and validate its topology", |_, _| Ok(()))
        .given("Forge can inspect the Service exposure before acquiring credentials", |_, _| Ok(()))
        .given("Forge can validate stream policy and consumer names from YAML", |_, _| Ok(()))
        .given("Forge can load the tracked release consumer declarations", |_, _| Ok(()))
        .given("Forge can validate consumer names from a release topology declaration", |_, _| Ok(()))
        .when("the declaration repeats a release consumer name", |world, _| {
            world.configure(&DECLARATION.replace("  - pg-proxy", "  - portal"));
            Ok(())
        })
        .then("the broker receives a distinct release consumer identity for each declared runtime role", |world, _| {
            let requests = world.broker.0.borrow();
            let mut targets: Vec<serde_json::Value> = serde_json::from_str(include_str!("../../../../resources/deploy/k8s/charts/forge-jetstream/files/release-roles.json")).unwrap();
            let extra: Vec<serde_json::Value> = serde_json::from_str(include_str!("../../../../resources/deploy/k8s/charts/forge-jetstream/files/owned-release-consumers.json")).unwrap();
            targets.extend(extra);
            let principals: Vec<_> = targets.iter().map(|target| target["name"].as_str().unwrap()).collect();
            ensure(
                requests.len() == 1
                    && principals
                        == [
                            "portal",
                            "mcp",
                            "source-agent",
                            "ci",
                            "pg-proxy",
                            "event-relay",
                            "branch-guardian",
                            "github-observer",
                            "github-ingress"
                        ]
                    && requests[0].topology.release_consumers == principals,
                "each runtime role needs its own declared durable consumer",
            )
        })
        .when("the topology command receives the tracked declaration", |world, _| {
            world.configure(DECLARATION);
            Ok(())
        })
        .when("the discovered broker is exposed as a NodePort", |world, _| {
            world.kubernetes.public = true;
            world.configure(DECLARATION);
            Ok(())
        })
        .when("the declaration lists the same task pool twice", |world, _| {
            world.configure(&DECLARATION.replace("- agy-primary", "- codex-primary"));
            Ok(())
        })
        .then("the broker receives the declared policies and the operator sees only the consumer counts", |world, _| {
            let requests = world.broker.0.borrow();
            ensure(requests.len() == 1, "expected one bounded broker operation")?;
            ensure(requests[0].endpoint == "nats://10.43.4.9:4222", "expected the private Service")?;
            ensure(requests[0].credentials.username == "admin", "expected the broker credential")?;
            ensure(requests[0].topology.task_max_age == std::time::Duration::from_secs(604800), "task hints must expire without deleting durable tasks")?;
            ensure(requests[0].topology.task_max_bytes == 268435456, "expected the tracked task limit")?;
            ensure(requests[0].topology.guardian_streams, "the topology must provision both guardian streams")?;
            let report = world.result.as_ref().and_then(|result| result.as_ref().ok());
            let principals: Vec<String> = serde_json::from_str(include_str!("../../../../resources/deploy/k8s/charts/forge-jetstream/files/workspace-agents.json")).unwrap();
            ensure(requests[0].topology.workspace_consumers == principals, "every proxy requires its declared broker principal")?;
            let has_mac = requests[0]
                .topology
                .task_pools
                .iter()
                .any(|p| p == "mac-drive-ingest");
            ensure(has_mac, "expected mac-drive-ingest task consumer")?;
            let expected = Report {
                task_consumers: 8,
                release_consumers: 9,
                workspace_consumers: 4,
            };
            ensure(report == Some(&expected), "expected only consumer counts")
        })
        .then("Forge rejects the endpoint and the credential and broker ports have no calls", |world, _| {
            ensure(matches!(world.result, Some(Err(K8sError::Validation(_)))), "expected invalid endpoint")?;
            ensure(world.kubernetes.calls.borrow().len() == 1, "credential lookup must not run")?;
            ensure(world.broker.0.borrow().is_empty(), "broker must not be contacted")
        })
        .then("validation fails before the Kubernetes and broker ports receive a request", |world, _| {
            ensure(matches!(world.result, Some(Err(K8sError::Validation(_)))), "expected invalid topology")?;
            ensure(world.kubernetes.calls.borrow().is_empty(), "Kubernetes must not be contacted")?;
            ensure(world.broker.0.borrow().is_empty(), "broker must not be contacted")
        });
    let report = verify(
        include_str!("../features/forge_jetstream_provision.feature"),
        &steps,
    )
    .expect("JetStream provisioning scenarios");
    assert_eq!(report.scenarios, 5);
}

#[test]
fn finite_delivery_or_invalid_retention_is_refused_before_external_io() {
    for ttl in [
        "",
        "task_max_age_seconds: 3599",
        "task_max_age_seconds: 2678401",
    ] {
        let mut world = World::default();
        let declaration = DECLARATION
            .replace("task_max_age_seconds: 604800", ttl)
            .replace("task_max_deliver: null", "task_max_deliver: 3");
        world.configure(&declaration);
        assert!(matches!(world.result, Some(Err(K8sError::Validation(_)))));
        assert!(world.broker.0.borrow().is_empty());
        assert!(world.kubernetes.calls.borrow().is_empty());
    }
}
