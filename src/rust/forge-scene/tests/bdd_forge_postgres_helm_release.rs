use forge_clients::fs::{FsOps, FsRequest, FsService, MemoryFsClient};
use forge_core::bridge::DispatchError;
use forge_core::ingress::{Envelope, Header, RouteKey};
use forge_core::io_client::IoClient;
use forge_k8s::bridge::{
    build_bridge, K8sBridgeContext, K8sBridgeState, K8sCallerContext, K8sPayload, K8sResponse,
    CONTRACT_VERSION, ROUTE_POSTGRES_INSTALL, ROUTE_POSTGRES_PLAN,
};
use forge_k8s::config::K8sConfig;
use forge_k8s::error::K8sError;
use forge_k8s::helm::{parse::parse_rendered_documents, postgres::PostgresReport};
use forge_k8s::port::{HelmInstallMode, HelmRequest, HelmResponse, MemoryHttpProbeClient};
use forge_k8s::recorded::RecordedLiveSmokeCluster;
use forge_scene::bdd::{ensure, verify, Steps};
use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;

const CHART_ROOT: &str = "/charts";
const RELEASE_DIR: &str = "/charts/postgres-release";
const CHART_VERSION: &str = "0.22.1";
const ARCHIVE: &str = "postgres-0.22.1.tgz";
const ARCHIVE_BYTES: &[u8] = b"fixture chart archive";
const DEFAULTS: &str = "
auth: {database: postgres, password: '', existingSecret: ''}
persistence: {enabled: false, storageClass: '', size: 1Gi}
service: {type: ClusterIP}
";
const OPERATOR_VALUES: &str = "# keep the operator comment
auth: {database: inventory}
persistence: {enabled: true, storageClass: local-path, size: 16Gi}
service: {type: ClusterIP}
";
const RENDER: &str = "
kind: Secret
metadata: {name: postgres-credential}
data: {password: fixture-password}
---
kind: Service
metadata: {name: postgres}
---
kind: StatefulSet
metadata: {name: postgres}
";

#[derive(Clone, Default)]
struct HelmFixture {
    fs: MemoryFsClient,
    requests: Rc<RefCell<Vec<HelmRequest>>>,
    rendered_values: Rc<RefCell<Vec<u8>>>,
    reject_preflight: bool,
}

impl IoClient for HelmFixture {
    type Request = HelmRequest;
    type Response = HelmResponse;
    type Error = K8sError;

    fn execute(&self, request: HelmRequest) -> Result<HelmResponse, K8sError> {
        self.requests.borrow_mut().push(request.clone());
        let stdout = match request {
            HelmRequest::RepoAdd { .. } => "",
            HelmRequest::SearchRepo { .. } => {
                r#"[
                {"name":"cloudpirates/postgres-operator","version":"1.0.0","app_version":"1"},
                {"name":"cloudpirates/postgres","version":"0.22.1","app_version":"18.7.0"}
            ]"#
            }
            HelmRequest::Pull {
                workspace, version, ..
            } => {
                self.fs.seed_file(
                    workspace.join(format!("postgres-{version}.tgz")),
                    ARCHIVE_BYTES,
                );
                ""
            }
            HelmRequest::Install {
                chart,
                values_file,
                mode,
                ..
            } => {
                let fs = FsService::from_io(self.fs.clone());
                let root = Path::new(CHART_ROOT);
                if fs.read_bytes(root.join(chart))? != ARCHIVE_BYTES {
                    return Err(K8sError::Io("Helm received the wrong chart bytes".into()));
                }
                if mode != HelmInstallMode::Inspect {
                    let values_file = values_file
                        .ok_or_else(|| K8sError::Io("expected staged values for install".into()))?;
                    if fs.read_bytes(root.join(values_file))?
                        != self.rendered_values.borrow().as_slice()
                    {
                        return Err(K8sError::Io(
                            "Helm received different values from the reviewed render".into(),
                        ));
                    }
                }
                if mode == HelmInstallMode::Preflight && self.reject_preflight {
                    return Ok(HelmResponse {
                        exit_code: 1,
                        stdout: String::new(),
                        stderr: "fixture rejected server dry run".into(),
                    });
                }
                ""
            }
            HelmRequest::ShowValues { .. } => DEFAULTS,
            HelmRequest::Template { values_files, .. } => {
                let [values_file] = values_files.as_slice() else {
                    return Err(K8sError::Io(
                        "expected one values file for the render".into(),
                    ));
                };
                *self.rendered_values.borrow_mut() =
                    FsService::from_io(self.fs.clone()).read_bytes(values_file.clone())?;
                RENDER
            }
            other => return Err(K8sError::Io(format!("unexpected Helm operation {other:?}"))),
        };
        Ok(HelmResponse {
            exit_code: 0,
            stdout: stdout.into(),
            stderr: String::new(),
        })
    }
}

#[derive(Default)]
struct World {
    helm: HelmFixture,
    plan: Option<PostgresReport>,
    install: Option<Result<PostgresReport, DispatchError<K8sError>>>,
}

impl World {
    fn dispatch(
        &self,
        route: &str,
        payload: K8sPayload,
        caller: K8sCallerContext,
    ) -> Result<PostgresReport, DispatchError<K8sError>> {
        let mut config = K8sConfig::default();
        config.helm.chart_root = CHART_ROOT.into();
        let bridge = build_bridge(&config).unwrap();
        let state = K8sBridgeState::new(
            config,
            RecordedLiveSmokeCluster::new().k3s(),
            self.helm.clone(),
            MemoryHttpProbeClient::new(),
            Arc::new(FsService::from_io(self.helm.fs.clone())),
        );
        let header = Header::new(
            RouteKey::new(route, CONTRACT_VERSION).unwrap(),
            "postgres-helm",
        )
        .unwrap();
        let response = bridge.dispatch(
            Envelope::new(header, payload),
            &K8sBridgeContext { caller, state },
        )?;
        let K8sResponse::Postgres(report) = response.payload else {
            panic!("expected PostgreSQL report");
        };
        Ok(report)
    }

    fn plan(&mut self) -> Result<(), String> {
        self.helm.fs.seed_dir(RELEASE_DIR);
        self.plan = Some(
            self.dispatch(
                ROUTE_POSTGRES_PLAN,
                K8sPayload::PostgresPlan,
                K8sCallerContext::read_only(),
            )
            .map_err(|error| error.to_string())?,
        );
        Ok(())
    }

    fn install(&mut self) {
        self.install = Some(self.dispatch(
            ROUTE_POSTGRES_INSTALL,
            K8sPayload::PostgresInstall,
            K8sCallerContext::mutating_namespace("database"),
        ));
    }

    fn fs(&self) -> FsService {
        FsService::from_io(self.helm.fs.clone())
    }

    fn read(&self, filename: &str) -> Result<Vec<u8>, String> {
        self.fs()
            .read_bytes(Path::new(RELEASE_DIR).join(filename))
            .map_err(|error| error.to_string())
    }

    fn install_succeeded(&self) -> Result<(), String> {
        ensure(
            matches!((&self.install, &self.plan), (Some(Ok(installed)), Some(plan)) if installed == plan),
            "expected the reviewed plan report from a successful install",
        )
    }
}

#[test]
fn postgres_helm_release_is_planned_and_installed_through_the_forge_bridge() {
    let steps = Steps::<World>::new()
        .given("Forge can plan PostgreSQL against a private staging workspace", |_, _| Ok(()))
        .given("Forge can reuse an existing PostgreSQL values declaration", |world, _| {
            world.helm.fs.seed_file(Path::new(RELEASE_DIR).join("data.yaml"), OPERATOR_VALUES.as_bytes());
            Ok(())
        })
        .given("Forge can install a PostgreSQL release from reviewed artifacts", |world, _| {
            world.plan()?;
            world.helm.requests.borrow_mut().clear();
            Ok(())
        })
        .when("the operator requests a PostgreSQL plan", |world, _| world.plan())
        .when("the operator installs the cached chart", |world, _| {
            world.install();
            Ok(())
        })
        .when("the operator installs after the archive cache is removed", |world, _| {
            world.fs().execute(FsRequest::RemoveFile(Path::new(RELEASE_DIR).join(ARCHIVE)))
                .map_err(|error| error.to_string())?;
            world.install();
            Ok(())
        })
        .when("the operator installs after {} changes", |world, args| {
            world.helm.fs.seed_file(Path::new(RELEASE_DIR).join(&args[0]), b"changed".as_slice());
            world.install();
            Ok(())
        })
        .when("the server rejects PostgreSQL preflight", |world, _| {
            world.helm.reject_preflight = true;
            world.install();
            Ok(())
        })
        .then("Forge searches for the chart, downloads the selected version, inspects it, and renders the values in order", |world, _| {
            let calls = world.helm.requests.borrow();
            ensure(matches!(calls.as_slice(), [
                HelmRequest::RepoAdd { name, workspace, .. },
                HelmRequest::SearchRepo { chart, workspace: search_workspace },
                HelmRequest::Pull { chart: pull_chart, version, workspace: pull_workspace },
                HelmRequest::Install { release, chart: inspected, namespace, values_file: None, mode: HelmInstallMode::Inspect },
                HelmRequest::ShowValues { chart: shown },
                HelmRequest::Template { chart_dir, namespace: render_ns, values_files, .. },
            ] if name == "cloudpirates" && chart == "cloudpirates/postgres" && chart == pull_chart
                && version == CHART_VERSION && workspace == search_workspace && workspace == pull_workspace
                && release == "postgres" && namespace == "database" && render_ns == namespace
                && inspected == shown && shown == chart_dir && inspected.ends_with(ARCHIVE)
                && values_files == &[workspace.join("data.yaml")]),
                format!("expected the ordered plan operations, got {calls:?}"))
        })
        .then("the published values and chart lock describe the PostgreSQL release", |world, _| {
            let report = world.plan.as_ref().unwrap();
            let lock: PostgresReport = serde_yaml_ng::from_slice(&world.read("chart.lock.yaml")?).map_err(|error| error.to_string())?;
            let values: serde_yaml_ng::Value = serde_yaml_ng::from_slice(&world.read("data.yaml")?).map_err(|error| error.to_string())?;
            ensure(&lock == report && lock.version == CHART_VERSION && lock.app_version == "18.7.0", "expected the selected version in the lock")?;
            ensure(world.read(ARCHIVE)? == ARCHIVE_BYTES, "expected the downloaded archive in cache")?;
            ensure(values["auth"]["database"].as_str() == Some("homelab")
                && values["service"]["type"].as_str() == Some("ClusterIP")
                && values["persistence"]["enabled"].as_bool() == Some(true), "expected persistent PostgreSQL with an internal Service")
        })
        .then("the reviewable manifest includes the workload and omits generated credentials", |world, _| {
            let rendered = String::from_utf8(world.read("rendered.yaml")?).map_err(|error| error.to_string())?;
            let documents = parse_rendered_documents(&rendered).map_err(|error| error.to_string())?;
            let kinds: Vec<_> = documents.iter().map(|doc| doc["kind"].as_str()).collect();
            ensure(kinds == [Some("Service"), Some("StatefulSet")] && !rendered.contains("fixture-password"), "expected only public review documents")
        })
        .then("the operator values remain byte for byte and appear in the render request", |world, _| {
            let expected = OPERATOR_VALUES.as_bytes();
            ensure(world.read("data.yaml")? == expected && world.helm.rendered_values.borrow().as_slice() == expected, "expected the operator values to be preserved")
        })
        .then("Forge uses the staged values for server preflight before live apply", |world, _| {
            world.install_succeeded()?;
            let calls = world.helm.requests.borrow();
            ensure(matches!(calls.as_slice(), [
                HelmRequest::ShowValues { chart: shown },
                HelmRequest::Install { chart, values_file: Some(values), mode: HelmInstallMode::Preflight, .. },
                HelmRequest::Install { chart: applied, values_file: Some(applied_values), mode: HelmInstallMode::Apply, .. },
            ] if shown == chart && chart == applied && chart.ends_with(ARCHIVE)
                && values == applied_values && values.ends_with("data.yaml") && values.parent() == chart.parent()),
                format!("expected preflight and apply with the same staged inputs, got {calls:?}"))
        })
        .then("Forge fetches the locked version before running preflight and applying the release", |world, _| {
            world.install_succeeded()?;
            let calls = world.helm.requests.borrow();
            ensure(matches!(calls.as_slice(), [
                HelmRequest::RepoAdd { .. },
                HelmRequest::Pull { chart, version, .. },
                HelmRequest::ShowValues { .. },
                HelmRequest::Install { mode: HelmInstallMode::Preflight, .. },
                HelmRequest::Install { mode: HelmInstallMode::Apply, .. },
            ] if chart == "cloudpirates/postgres" && version == CHART_VERSION),
                format!("expected a pinned pull without a new search, got {calls:?}"))
        })
        .then("Forge reports a lock mismatch for {} before invoking Helm", |world, args| {
            ensure(matches!(&world.install, Some(Err(DispatchError::Handler(K8sError::Validation(message))))
                if message.starts_with(&format!("{} does not match the chart lock", args[0]))),
                format!("expected a lock mismatch for {}", args[0]))?;
            ensure(world.helm.requests.borrow().is_empty(), "the lock mismatch must prevent Helm operations")
        })
        .then("Forge reports the preflight error without a live apply", |world, _| {
            ensure(matches!(&world.install, Some(Err(DispatchError::Handler(K8sError::CommandFailed { command, exit_code: 1, stderr })))
                if command == "helm install" && stderr == "fixture rejected server dry run"), "expected the original Helm error")?;
            let calls = world.helm.requests.borrow();
            ensure(matches!(calls.as_slice(), [
                HelmRequest::ShowValues { .. },
                HelmRequest::Install { mode: HelmInstallMode::Preflight, .. },
            ]), format!("preflight failure must prevent live apply, got {calls:?}"))
        })
        .then("Forge removes the staging workspace", |world, _| {
            let requests = world.helm.fs.recorded_requests();
            let created = requests.iter().filter(|request| matches!(request, FsRequest::CreateTempDir { .. })).count();
            let removed: Vec<_> = requests.iter().filter_map(|request| match request {
                FsRequest::RemoveDirAll(path) => Some(path),
                _ => None,
            }).collect();
            ensure(created > 0 && created == removed.len(), "expected a cleanup for every staging directory")?;
            for path in removed {
                ensure(path.parent() == Some(Path::new(RELEASE_DIR)), "cleanup must stay inside the release directory")?;
            }
            let entries = world.fs().list_dir(RELEASE_DIR.into()).map_err(|error| error.to_string())?;
            ensure(entries.iter().all(|entry| !entry.starts_with(".forge-postgres-")), "expected no remaining staging directories")
        });
    let report = verify(
        include_str!("../features/forge_postgres_helm_release.feature"),
        &steps,
    )
    .unwrap();
    assert_eq!(report.scenarios, 8);
}
