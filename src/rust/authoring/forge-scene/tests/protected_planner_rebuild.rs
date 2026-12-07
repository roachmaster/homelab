//! Exercise the registered verification command, protected chart and digest checks with a disposable cluster boundary.
#[path = "bdd_forge_pipeline_artifacts/fixtures.rs"]
mod fixtures;
#[path = "bdd_forge_pipeline_artifacts/planner.rs"]
mod planner;
use fixtures::{completed_job, BINARY, MAIN};
use forge_clients::{
    fs::{FsRequest, FsResponse, FsService, MemoryFsClient},
    process::{boot::Config, ProcessService, SystemProcessClient},
};
use forge_core::{
    ingress::{Envelope, Header, RouteKey},
    io_client::IoClient,
};
use forge_ci_common::pipeline_policy::{plan_pipeline, PipelineScope};
use forge_k8s::{
    bridge::{CONTRACT_VERSION, ROUTE_RUNTIME_RELEASE_VERIFY_CI},
    build_bridge,
    port::{HelmRequest, HelmResponse, K3sRequest, K3sResponse},
    runtime_release::{ci_smoke::VerifyInput, Input, RuntimeRole},
    CliHelmClient, HelmConfig, K8sBridgeContext, K8sBridgeState, K8sCallerContext, K8sConfig,
    K8sError, K8sPayload, MemoryHttpProbeClient,
};
use forge_work::canonical::sha256_hex;
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::{Arc, Mutex},
};

const OUTPUT: &str = "/mnt/data/homelab-build/forge-rebuild-case/output";
const NAMESPACE_UID: &str = "aa000000-0000-4000-8000-000000000001";
const REBUILD_JOB: &str = "aa000000-0000-4000-8000-000000000002";
const REBUILD_POD: &str = "aa000000-0000-4000-8000-000000000003";
const SMOKE_JOB: &str = "aa000000-0000-4000-8000-000000000004";
const SMOKE_POD: &str = "aa000000-0000-4000-8000-000000000005";

#[derive(Default)]
struct State {
    rendered: BTreeMap<String, Value>,
    applied: Option<Value>,
    applied_names: Vec<String>,
    deleted: bool,
    namespaces_created: usize,
    corrupt: bool,
    wrong_digest: bool,
}

#[derive(Clone, Default)]
struct Cluster(Arc<Mutex<State>>);

#[derive(Clone)]
struct Helm {
    cluster: Cluster,
}
impl IoClient for Helm {
    type Request = HelmRequest;
    type Response = HelmResponse;
    type Error = K8sError;
    fn execute(&self, req: HelmRequest) -> Result<HelmResponse, K8sError> {
        match req {
            HelmRequest::RuntimeSmokeTemplate {
                release,
                namespace,
                values,
                ..
            } => {
                let role = values["role"].clone();
                let chart = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                    .join("../../../../src/resources/deploy/k8s/charts/forge-runtime-smoke")
                    .canonicalize()
                    .unwrap();
                let config = HelmConfig {
                    chart_root: chart.parent().unwrap().to_owned(),
                    ..HelmConfig::default()
                };
                let helm = CliHelmClient::new(
                    config,
                    Arc::new(ProcessService::from_io(SystemProcessClient::new(
                        Config::default(),
                    ))),
                );
                let response = helm.execute(HelmRequest::Template {
                    release,
                    namespace: namespace.clone(),
                    chart_dir: chart,
                    values_files: vec![],
                    set_values: BTreeMap::new(),
                    set_string_values: values,
                })?;
                assert_eq!(
                    response.exit_code, 0,
                    "local protected chart failed to render"
                );
                let mut inspected = 0;
                for document in serde_yaml_ng::Deserializer::from_str(&response.stdout) {
                    let mut obj = Value::deserialize(document).unwrap();
                    if obj["kind"] == "Job" {
                        obj["metadata"]["namespace"] = json!(namespace);
                        obj["metadata"]["uid"] = json!(if role == "ci-build" {
                            REBUILD_JOB
                        } else {
                            SMOKE_JOB
                        });
                        self.cluster
                            .0
                            .lock()
                            .unwrap()
                            .rendered
                            .insert(role.clone(), obj);
                        inspected += 1;
                    }
                }
                assert_eq!(inspected, 1);
                Ok(response)
            }
            HelmRequest::RuntimeSmokeUpgrade {
                values, dry_run, ..
            } => {
                let role = &values["role"];
                let mut state = self.cluster.0.lock().unwrap();
                let mut obj = state.rendered[role].clone();
                if !dry_run {
                    if state.corrupt && role == "ci-build" {
                        obj["spec"]["template"]["spec"]["initContainers"][8]["args"] =
                            json!(["--version"]);
                    }
                    state.applied_names.push(role.clone());
                    state.applied = Some(obj);
                }
                Ok(HelmResponse {
                    exit_code: 0,
                    stdout: String::new(),
                    stderr: String::new(),
                })
            }
            req => panic!("unexpected Helm operation {req:?}"),
        }
    }
}

impl IoClient for Cluster {
    type Request = K3sRequest;
    type Response = K3sResponse;
    type Error = K8sError;
    fn execute(&self, req: K3sRequest) -> Result<K3sResponse, K8sError> {
        let mut state = self.0.lock().unwrap();
        let mut code = 0;
        let mut stderr = String::new();
        let stdout=match req{
            K3sRequest::Hostname=>b"mission-control".to_vec(),
            K3sRequest::RuntimeMainCommit=>MAIN.as_bytes().to_vec(),
            K3sRequest::KubectlGet{resource,namespace:Some(ns),..} if ns=="cicd"=>{
                if resource.starts_with("job/forge-ci-main-build-"){
                    let mut original:Value=serde_json::from_slice(&completed_job(RuntimeRole::Ci)).unwrap();
                    original["spec"]["template"]["spec"]["volumes"][0]["hostPath"]["path"]=json!(OUTPUT);
                    original.to_string().into_bytes()
                }else{planner::registry_observation(&resource)}
            }
            K3sRequest::CreateRuntimeSmokeNamespace{namespace}=>{state.namespaces_created+=1; json!({"metadata":{"name":namespace,"uid":NAMESPACE_UID}}).to_string().into_bytes()},
            K3sRequest::DeleteRuntimeSmokeNamespace{uid,..}=>{assert_eq!(uid,NAMESPACE_UID);state.deleted=true;vec![]}
            K3sRequest::KubectlWait{condition,..}=>{assert!(condition=="condition=Complete" || (condition=="delete" && state.deleted));vec![]}
            K3sRequest::KubectlGet{resource,..} if resource.starts_with("namespace/")=>{
                assert!(state.deleted); code=1;stderr="(NotFound)".into();vec![]
            }
            K3sRequest::KubectlGet{resource,selector,..}=>{
                let job=state.applied.as_ref().unwrap();
                let name=job["metadata"]["name"].as_str().unwrap();
                let uid=&job["metadata"]["uid"];
                if resource=="pods"{
                    assert_eq!(selector.as_deref(),Some(format!("job-name={name}").as_str()));
                    let pod_uid=if uid==REBUILD_JOB{REBUILD_POD}else{SMOKE_POD};
                    json!({"items":[{"metadata":{"name":"issued-pod","uid":pod_uid,"ownerReferences":[{"kind":"Job","uid":uid,"controller":true}]},
                        "status":{"phase":"Succeeded"},"spec":job["spec"]["template"]["spec"]}]}).to_string().into_bytes()
                }else{assert_eq!(resource,format!("job/{name}"));job.to_string().into_bytes()}
            }
            K3sRequest::WorkloadLogs{container,..}=>match container.as_str(){
                "verify-inputs"=>b"/sealed/candidate.bundle: OK\n/sealed/cargo-registry.tar: OK\n".to_vec(),
                "sealed-input-digests"=>format!("{}  /sealed/candidate.bundle\n{}  /sealed/cargo-registry.tar\n","e".repeat(64),"d".repeat(64)).into_bytes(),
                "verify-binary" if state.applied.as_ref().unwrap()["metadata"]["uid"]==REBUILD_JOB=>format!("{}  /out/target/release/forge-ci-service\n",sha256_hex(BINARY)).into_bytes(),
                "verify-binary"=>b"/runtime/forge-ci-service: OK\n".to_vec(),
                "observed-binary-digest" => {
                    let digest=if state.wrong_digest { "b".repeat(64) } else {sha256_hex(BINARY)};
                    format!("{digest}  /runtime/forge-ci-service\n").into_bytes()
                }
                "without-token"=>b"401\n".to_vec(),
                "plan"=>json!({"destination":"ci.pipeline.plan","contract_version":1,"request_id":"runtime-smoke",
                    "payload":{"kind":"pipeline_planned","plan":plan_pipeline(PipelineScope::Main)}}).to_string().into_bytes(),
                _=>panic!("unexpected container {container}")
            },
            req=>panic!("unexpected K3s operation {req:?}")
        };
        Ok(K3sResponse {
            exit_code: code,
            stdout,
            stderr,
        })
    }
}

#[test]
#[ignore = "requires the offline Helm executable to render the embedded workload"]
fn installed_smoke_command_persists_both_jobs_and_rejects_an_altered_rebuild() {
    for (corrupt, wrong_digest, other_binary) in [
        (false, false, false),
        (true, false, false),
        (false, true, false),
        (false, false, true),
    ] {
        let fs = MemoryFsClient::new();
        for dir in
            std::path::Path::new("/var/lib/forge-provisioning/delivery-ci-results").ancestors()
        {
            fs.seed_protected_dir(dir);
        }
        let artifact = PathBuf::from(OUTPUT).join("target/release/forge-ci-service");
        let mut config = K8sConfig::default();
        let cfg = PathBuf::from("/fixture/owned-kubeconfig");
        fs.seed_root_owned_file(&cfg, b"scripted isolated API");
        config.k3s.kubeconfig_path = Some(cfg.clone());
        config.helm.kubeconfig_path = Some(cfg);
        // Only the captured input and protected main receipt are valid initially.
        // No action-scoped proof for this build exists before dispatch.
        planner::seed(&fs, false);
        let supplied: &[u8] = if other_binary {
            b"different executable"
        } else {
            BINARY
        };
        fs.seed_file(&artifact, supplied);
        let cluster = Cluster::default();
        cluster.0.lock().unwrap().corrupt = corrupt;
        cluster.0.lock().unwrap().wrong_digest = wrong_digest;
        let context = K8sBridgeContext {
            caller: K8sCallerContext {
                allow_mutation: true,
                allow_dry_run_only: false,
                ..K8sCallerContext::read_only()
            },
            state: K8sBridgeState::new(
                config.clone(),
                cluster.clone(),
                Helm {
                    cluster: cluster.clone(),
                },
                MemoryHttpProbeClient::new(),
                Arc::new(FsService::from_io(ProtectedStage { files: fs.clone() })),
            ),
        };
        let bridge = build_bridge(&config).unwrap();
        let req = VerifyInput {
            artifact: Input {
                artifact,
                role: RuntimeRole::Ci,
                sha256: sha256_hex(supplied),
                commit: MAIN.into(),
            },
            action_id: planner::ACTION.into(),
        };
        let route = RouteKey::new(ROUTE_RUNTIME_RELEASE_VERIFY_CI, CONTRACT_VERSION).unwrap();
        let envelope = Envelope::new(
            Header::new(route, "smoke-testing-custody").unwrap(),
            K8sPayload::RuntimeReleaseVerifyCi(req),
        );
        let result = bridge.dispatch(envelope, &context);
        let state = cluster.0.lock().unwrap();
        let writes: Vec<_> = fs
            .recorded_requests()
            .into_iter()
            .filter_map(|r| match r {
                FsRequest::PublishProtectedReport { bytes, .. } => {
                    Some(serde_json::from_slice::<Value>(&bytes).unwrap())
                }
                _ => None,
            })
            .collect();
        if other_binary {
            assert!(format!("{:?}", result.err()).contains("differs from protected main"));
            assert_eq!(state.namespaces_created, 0);
            assert!(state.applied_names.is_empty() && writes.is_empty());
            continue;
        }
        assert!(
            state.deleted,
            "the exact fixture namespace must be cleaned before evidence"
        );
        if corrupt {
            assert!(format!("{:?}", result.err()).contains("completed Job differs"));
            assert_eq!(state.applied_names, ["ci-build"]);
            assert!(writes.is_empty());
        } else if wrong_digest {
            assert!(format!("{:?}", result.err()).contains("checksum or authorization"));
            assert_eq!(state.applied_names, ["ci-build", "ci"]);
            assert!(writes.is_empty());
        } else {
            assert!(result.is_ok(), "{:?}", result.err());
            assert_eq!(state.applied_names, ["ci-build", "ci"]);
            assert_eq!(writes.len(), 1);
            for (field, expected) in [
                ("namespace_uid", NAMESPACE_UID),
                ("rebuild_job_uid", REBUILD_JOB),
                ("rebuild_pod_uid", REBUILD_POD),
                ("smoke_job_uid", SMOKE_JOB),
                ("smoke_pod_uid", SMOKE_POD),
            ] {
                assert_eq!(writes[0][field], expected, "{field}");
            }
        }
    }
}

/// Simulate writes made by the protected host identity in this test's own in-memory filesystem.
#[derive(Clone)]
struct ProtectedStage {
    files: MemoryFsClient,
}
impl IoClient for ProtectedStage {
    type Request = FsRequest;
    type Response = FsResponse;
    type Error = forge_clients::fs::FsError;
    fn execute(&self, request: FsRequest) -> Result<FsResponse, Self::Error> {
        if let FsRequest::WriteBytes { path, bytes } = &request {
            assert!(path.starts_with("/var/lib/forge-provisioning/delivery-ci-results"));
            self.files.seed_root_owned_file(path, bytes.as_slice());
        }
        self.files.execute(request)
    }
}
