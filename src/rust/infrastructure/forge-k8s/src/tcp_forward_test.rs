use super::*;
use forge_clients::fs::{FsService, MemoryFsClient};
use serde_json::json;
use std::cell::RefCell;
use std::collections::VecDeque;

const ROUTE_FILE: &str = "/config/postgres16.yaml";
const DECLARATION: &str =
    include_str!("../../../../resources/deploy/k8s/environments/mission-control/postgres16.yaml");
const STAGE: &str = "/etc/systemd/system/forge-postgres-tcp-1";

enum Expected {
    Request(K3sRequest),
    ReloadScram,
}

struct Exchange {
    expected: Expected,
    response: K3sResponse,
}

struct Script<'a> {
    next: RefCell<VecDeque<Exchange>>,
    storage: &'a MemoryFsClient,
}

impl IoClient for Script<'_> {
    type Request = K3sRequest;
    type Response = K3sResponse;
    type Error = K8sError;

    fn execute(&self, request: K3sRequest) -> Result<K3sResponse, K8sError> {
        let step = self
            .next
            .borrow_mut()
            .pop_front()
            .unwrap_or_else(|| panic!("unexpected K3s request: {request:?}"));
        match step.expected {
            Expected::Request(expected) => assert_eq!(request, expected),
            Expected::ReloadScram => {
                let K3sRequest::PostgresSchema {
                    database,
                    pod,
                    sql,
                    budget,
                } = request
                else {
                    panic!("expected PostgreSQL authentication reload, received {request:?}");
                };
                assert_eq!(database, "postgres");
                assert_eq!(pod, "postgres16-0");
                assert_eq!(budget, crate::port::PostgresSchemaBudget::Mutate);
                let sql = String::from_utf8(sql).unwrap();
                assert!(sql.contains("pg_hba_file_rules WHERE error IS NOT NULL"));
                assert!(sql.contains("database = ARRAY['forge_agent']"));
                assert!(sql.contains("user_name = ARRAY['forge_gpu_worker', 'muse_events']"));
                assert!(sql.contains("address = '10.42.0.1' AND netmask = '255.255.255.255'"));
                assert!(sql.contains("auth_method = 'scram-sha-256'"));
                assert!(sql.contains("IF NOT pg_reload_conf()"));
                return Ok(step.response);
            }
        }
        if let K3sRequest::TcpForwardUnit(UnitAction::Verify(stage)) = request {
            let fs = FsService::from_io(self.storage.clone());
            assert!(fs.is_file(stage.join(SOCKET)).unwrap());
            assert!(fs.is_file(stage.join(SERVICE)).unwrap());
            assert!(self
                .storage
                .recorded_requests()
                .iter()
                .rev()
                .take_while(|request| !matches!(request, FsRequest::CreateTempDir { .. }))
                .all(|request| !matches!(request, FsRequest::Rename { .. })));
        }
        Ok(step.response)
    }
}

struct Fixture {
    storage: MemoryFsClient,
    fs: FsService,
}

impl Fixture {
    fn new(declaration: &str) -> Self {
        let storage = MemoryFsClient::new();
        storage.seed_file(ROUTE_FILE, declaration.as_bytes().to_vec());
        storage.seed_dir(SYSTEMD_DIR);
        let fs = FsService::from_io(storage.clone());
        Self { storage, fs }
    }

    fn run(
        &self,
        action: Action,
        exchanges: impl IntoIterator<Item = Exchange>,
    ) -> Result<Report, K8sError> {
        let k3s = Script {
            next: RefCell::new(exchanges.into_iter().collect()),
            storage: &self.storage,
        };
        let result = run(&self.fs, &k3s, Path::new(ROUTE_FILE), action);
        assert!(k3s.next.borrow().is_empty(), "expected more K3s requests");
        result
    }

    fn mutations_since(&self, offset: usize) -> Vec<FsRequest> {
        self.storage
            .recorded_requests()
            .into_iter()
            .skip(offset)
            .filter(|request| {
                !matches!(
                    request,
                    FsRequest::IsFile(_)
                        | FsRequest::FileLen(_)
                        | FsRequest::Exists(_)
                        | FsRequest::ReadBytes(_)
                )
            })
            .collect()
    }
}

fn response(exit_code: i32, stdout: Vec<u8>, stderr: &str) -> K3sResponse {
    K3sResponse {
        exit_code,
        stdout,
        stderr: stderr.into(),
    }
}

fn exchange(request: K3sRequest, stdout: Vec<u8>) -> Exchange {
    Exchange {
        expected: Expected::Request(request),
        response: response(0, stdout, ""),
    }
}

fn hostname(host: &str) -> Exchange {
    exchange(K3sRequest::Hostname, format!("{host}\n").into_bytes())
}

fn get(resource: &str, selector: Option<&str>, body: Value) -> Exchange {
    exchange(
        K3sRequest::KubectlGet {
            resource: resource.into(),
            namespace: Some("database".into()),
            all_namespaces: false,
            selector: selector.map(str::to_owned),
            output: Some(KubectlOutput::Json),
        },
        serde_json::to_vec(&body).unwrap(),
    )
}

fn service() -> Value {
    json!({"spec": {
        "clusterIP": "10.43.133.75",
        "type": "ClusterIP",
        "selector": {
            "app.kubernetes.io/name": "postgres",
            "app.kubernetes.io/instance": "postgres16"
        },
        "ports": [{"port": 5432, "protocol": "TCP"}]
    }})
}

fn service_reply(service: Value) -> Exchange {
    get("service/postgres16", None, service)
}

fn endpoint(port: u16, ready: bool, kind: &str) -> Value {
    json!({
        "ports": [{"port": port, "protocol": "TCP"}],
        "endpoints": [{"conditions": {"ready": ready}, "targetRef": {"kind": kind}}]
    })
}

fn endpoints(items: Vec<Value>) -> Exchange {
    get(
        "endpointslices",
        Some("kubernetes.io/service-name=postgres16"),
        json!({"items": items}),
    )
}

fn discovery_requests() -> [Exchange; 2] {
    [
        service_reply(service()),
        endpoints(vec![
            endpoint(6543, true, "Pod"),
            endpoint(5432, false, "Pod"),
            endpoint(5432, true, "Node"),
            endpoint(5432, true, "Pod"),
        ]),
    ]
}

fn apply_requests(sql_reply: K3sResponse) -> Vec<Exchange> {
    [hostname("mission-control")]
        .into_iter()
        .chain(discovery_requests())
        .chain([Exchange {
            expected: Expected::ReloadScram,
            response: sql_reply,
        }])
        .collect()
}

fn unit(action: UnitAction) -> Exchange {
    exchange(K3sRequest::TcpForwardUnit(action), Vec::new())
}

fn expected_report() -> Report {
    Report {
        listen: "127.0.0.1:5432".parse().unwrap(),
        backend: "10.43.133.75:5432".parse().unwrap(),
        namespace: "database".into(),
        service: "postgres16".into(),
    }
}

#[test]
fn plan_reads_only_the_declared_service_and_its_ready_postgres_endpoints() {
    let fixture = Fixture::new(DECLARATION);
    assert_eq!(
        fixture.run(Action::Plan, discovery_requests()),
        Ok(expected_report())
    );
    assert!(fixture.mutations_since(0).is_empty());
}

#[test]
fn apply_rejects_invalid_scope_before_touching_a_host_or_cluster() {
    for (field, replacement) in [
        ("listen: 127.0.0.1", "listen: 0.0.0.0"),
        ("namespace: database", "namespace: other"),
        ("source: 10.42.0.1", "source: 10.42.0.2"),
        ("targetPort: 5432", "targetPort: 6543"),
    ] {
        let fixture = Fixture::new(&DECLARATION.replace(field, replacement));
        assert_eq!(
            fixture.run(Action::Apply, []),
            Err(invalid(
                "declaration must preserve the private PostgreSQL TCP route and SCRAM role rule"
            )),
        );
        assert!(fixture.mutations_since(0).is_empty());
    }
    let fixture = Fixture::new(DECLARATION);
    assert_eq!(
        fixture.run(Action::Apply, [hostname("some-other-host")]),
        Err(invalid(
            "the TCP forward can only be applied on Mission Control"
        )),
    );
    assert!(fixture.mutations_since(0).is_empty());
}

#[test]
fn plan_rejects_incompatible_services_before_discovering_endpoints() {
    for (field, value, reason) in [
        (
            "clusterIP",
            json!("203.0.113.10"),
            "PostgreSQL has no private IPv4 ClusterIP",
        ),
        (
            "type",
            json!("NodePort"),
            "unexpected PostgreSQL Service contract",
        ),
        (
            "externalIPs",
            json!(["10.0.0.1"]),
            "unexpected PostgreSQL Service contract",
        ),
        (
            "selector",
            json!({"app.kubernetes.io/name": "postgres"}),
            "unexpected PostgreSQL Service contract",
        ),
        (
            "ports",
            json!([{"port": 5432, "protocol": "UDP"}]),
            "unexpected PostgreSQL Service contract",
        ),
    ] {
        let fixture = Fixture::new(DECLARATION);
        let mut service = service();
        service["spec"][field] = value;
        assert_eq!(
            fixture.run(Action::Plan, [service_reply(service)]),
            Err(invalid(reason)),
        );
        assert!(fixture.mutations_since(0).is_empty());
    }
}

#[test]
fn apply_stops_before_database_reload_when_there_is_no_ready_postgres_pod() {
    let fixture = Fixture::new(DECLARATION);
    assert_eq!(
        fixture.run(
            Action::Apply,
            [
                hostname("mission-control"),
                service_reply(service()),
                endpoints(vec![
                    endpoint(5432, false, "Pod"),
                    endpoint(5432, true, "Node")
                ]),
            ],
        ),
        Err(K8sError::NotReady(
            "PostgreSQL Service has no ready TCP endpoint".into()
        )),
    );
    assert!(fixture.mutations_since(0).is_empty());
}

#[test]
fn scram_reload_failure_stops_before_unit_staging() {
    let fixture = Fixture::new(DECLARATION);
    assert_eq!(
        fixture.run(
            Action::Apply,
            apply_requests(response(7, Vec::new(), "fixture rejected SCRAM rule"))
        ),
        Err(K8sError::CommandFailed {
            command: "reload the declared PostgreSQL TCP authentication rule".into(),
            exit_code: 7,
            stderr: "fixture rejected SCRAM rule".into(),
        }),
    );
    assert!(fixture.mutations_since(0).is_empty());
}

#[test]
fn apply_preserves_an_unmanaged_unit_without_invoking_systemd() {
    let fixture = Fixture::new(DECLARATION);
    let existing = Path::new(SYSTEMD_DIR).join(SERVICE);
    fixture
        .storage
        .seed_file(&existing, b"operator-maintained unit".to_vec());
    assert_eq!(
        fixture.run(Action::Apply, apply_requests(response(0, Vec::new(), ""))),
        Err(invalid("refusing to replace an unmanaged systemd unit")),
    );
    assert!(fixture.mutations_since(0).is_empty());
    assert_eq!(
        fixture.fs.read_bytes(existing).unwrap(),
        b"operator-maintained unit"
    );
}

#[test]
fn failed_unit_verification_cleans_staging_and_preserves_installed_files() {
    let fixture = Fixture::new(DECLARATION);
    let existing = Path::new(SYSTEMD_DIR).join(SERVICE);
    let old = format!("{MANAGED}previous managed unit");
    fixture
        .storage
        .seed_file(&existing, old.as_bytes().to_vec());
    let mut requests = apply_requests(response(0, Vec::new(), ""));
    requests.push(Exchange {
        expected: Expected::Request(K3sRequest::TcpForwardUnit(UnitAction::Verify(STAGE.into()))),
        response: response(2, Vec::new(), "fixture unit verification failure"),
    });
    assert_eq!(
        fixture.run(Action::Apply, requests),
        Err(K8sError::CommandFailed {
            command: "configure PostgreSQL TCP forwarding".into(),
            exit_code: 2,
            stderr: "fixture unit verification failure".into(),
        }),
    );
    assert!(matches!(
        fixture.mutations_since(0).as_slice(),
        [
            FsRequest::CreateTempDir { .. },
            FsRequest::WriteBytes { .. },
            FsRequest::WriteBytes { .. },
            FsRequest::RemoveDirAll(stage),
        ] if stage == Path::new(STAGE)
    ));
    assert_eq!(fixture.fs.read_bytes(existing).unwrap(), old.as_bytes());
    assert!(!fixture
        .fs
        .exists(Path::new(SYSTEMD_DIR).join(SOCKET))
        .unwrap());
    assert!(!fixture.fs.exists(STAGE.into()).unwrap());
}

#[test]
fn a_managed_proxy_update_publishes_only_changed_units_and_reapply_leaves_them_intact() {
    let fixture = Fixture::new(DECLARATION);
    let [(socket, socket_text), (service, service_text)] = unit_files(&expected_report());
    let root = Path::new(SYSTEMD_DIR);
    fixture
        .storage
        .seed_file(root.join(socket), socket_text.as_bytes().to_vec());
    fixture.storage.seed_file(
        root.join(service),
        format!("{MANAGED}old backend").into_bytes(),
    );
    let steady_state = [UnitAction::Reload, UnitAction::Start, UnitAction::Enable];
    let mut requests = apply_requests(response(0, Vec::new(), ""));
    requests.push(unit(UnitAction::Verify(STAGE.into())));
    requests.extend(steady_state.clone().map(unit));
    requests.push(unit(UnitAction::RefreshProxy));
    assert_eq!(fixture.run(Action::Apply, requests), Ok(expected_report()));
    assert!(matches!(
        fixture.mutations_since(0).as_slice(),
        [
            FsRequest::CreateTempDir { .. },
            FsRequest::WriteBytes { .. },
            FsRequest::WriteBytes { .. },
            FsRequest::Rename { from, to },
            FsRequest::RemoveDirAll(stage),
        ] if from == &Path::new(STAGE).join(service)
            && to == &root.join(service)
            && stage == Path::new(STAGE)
    ));
    assert_eq!(
        fixture.fs.read_bytes(root.join(service)).unwrap(),
        service_text.as_bytes()
    );
    assert_eq!(
        fixture.fs.read_bytes(root.join(socket)).unwrap(),
        socket_text.as_bytes()
    );
    assert!(!fixture.fs.exists(STAGE.into()).unwrap());

    let offset = fixture.storage.recorded_requests().len();
    let mut requests = apply_requests(response(0, Vec::new(), ""));
    requests.extend(steady_state.map(unit));
    assert_eq!(fixture.run(Action::Apply, requests), Ok(expected_report()));
    assert!(fixture.mutations_since(offset).is_empty());
}
