use forge_clients::process::{StdinPolicy, TimeoutPolicy};
use forge_k8s::base_image::ImageRecipe;
use forge_k8s::config::{HelmConfig, K3sConfig};
use forge_k8s::helm::args::build_helm_process_request;
use forge_k8s::k3s::args::build_k3s_process_request;
use forge_k8s::port::{
    HelmInstallMode, HelmRequest, HostService, K3sRequest, KubectlOutput, WorkloadLogTarget,
};
use forge_k8s::tcp_forward::UnitAction;
use forge_k8s::K8sError;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;

fn cfg() -> K3sConfig {
    let mut c = K3sConfig::default();
    c.kubeconfig_path = Some(PathBuf::from("/etc/rancher/k3s/k3s.yaml"));
    c.context_name = Some("default".into());
    c
}

fn helm_cfg() -> HelmConfig {
    let mut c = HelmConfig::default();
    c.kubeconfig_path = Some(PathBuf::from("/etc/rancher/k3s/k3s.yaml"));
    c.kube_context = Some("default".into());
    c
}

#[test]
fn k3s_args_covers_all_request_variants_and_rejects_bad_inputs() {
    let c = cfg();
    let mut no_kube = K3sConfig::default();
    no_kube.kubeconfig_path = None;
    let hex = "0123456789abcdef0123456789abcdef01234567";
    let digest = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    assert_eq!(
        build_k3s_process_request(&c, &K3sRequest::Hostname)
            .unwrap()
            .argv,
        ["hostname"]
    );
    assert_eq!(
        build_k3s_process_request(&c, &K3sRequest::K3sVersion)
            .unwrap()
            .argv,
        ["k3s", "--version"]
    );
    assert_eq!(
        build_k3s_process_request(&c, &K3sRequest::StopHostPostgresClients)
            .unwrap()
            .timeout,
        TimeoutPolicy::Bounded(Duration::from_secs(120))
    );
    for svc in [HostService::Ci, HostService::Mcp, HostService::SourceAgent] {
        for enabled in [true, false] {
            let p = build_k3s_process_request(
                &c,
                &K3sRequest::ControlHostService {
                    service: svc,
                    enabled,
                },
            )
            .unwrap();
            assert!(p.argv.contains(&"--".to_string()));
        }
    }
    assert!(
        build_k3s_process_request(&c, &K3sRequest::FenceHostPostgresSource)
            .unwrap()
            .argv
            .contains(&"mask".into())
    );
    assert!(
        build_k3s_process_request(&c, &K3sRequest::HostPostgresDump { globals: true })
            .unwrap()
            .argv
            .iter()
            .any(|a| a.contains("pg_dumpall"))
    );
    assert!(
        build_k3s_process_request(&c, &K3sRequest::HostPostgresDump { globals: false })
            .unwrap()
            .argv
            .iter()
            .any(|a| a.contains("pg_dump"))
    );
    assert!(matches!(
        build_k3s_process_request(
            &c,
            &K3sRequest::HostPostgresQuery {
                database: "forge".into(),
                sql: b"SELECT 1;".to_vec()
            }
        )
        .unwrap()
        .stdin,
        StdinPolicy::Bytes(_)
    ));
    assert!(build_k3s_process_request(
        &c,
        &K3sRequest::RestoreHostPostgresArchive(b"PGDMP".to_vec())
    )
    .unwrap()
    .argv
    .contains(&"pg_restore".into()));
    assert!(matches!(
        build_k3s_process_request(&no_kube, &K3sRequest::RestoreHostPostgresArchive(vec![1])),
        Err(K8sError::Config(_))
    ));

    let uid = "11111111-2222-3333-4444-555555555555";
    assert!(build_k3s_process_request(
        &c,
        &K3sRequest::DeletePostgresManagerDraft {
            uid: uid.into(),
            resource_version: "42".into(),
            volume_claim_uid: Some(uid.into())
        }
    )
    .is_ok());
    assert!(build_k3s_process_request(
        &c,
        &K3sRequest::DeletePostgresManagerDraft {
            uid: uid.into(),
            resource_version: "42".into(),
            volume_claim_uid: None
        }
    )
    .is_ok());
    assert!(build_k3s_process_request(
        &no_kube,
        &K3sRequest::DeletePostgresManagerDraft {
            uid: "bad".into(),
            resource_version: "x".into(),
            volume_claim_uid: None
        }
    )
    .is_err());

    assert!(build_k3s_process_request(&c, &K3sRequest::ReadJetStreamAdmin).is_ok());
    assert!(build_k3s_process_request(&no_kube, &K3sRequest::ReadJetStreamAdmin).is_err());
    assert!(build_k3s_process_request(&c, &K3sRequest::ReadPostgresManagerCredentials).is_ok());
    assert!(
        build_k3s_process_request(&no_kube, &K3sRequest::ReadPostgresManagerCredentials).is_err()
    );

    assert!(build_k3s_process_request(&c, &K3sRequest::RuntimeMainCommit).is_ok());
    assert!(build_k3s_process_request(
        &c,
        &K3sRequest::InstallRuntimeBinary {
            artifact: PathBuf::from("/tmp/forge-pg-proxy"),
            destination: PathBuf::from("/opt/homelab-forge/releases/abc/bin/forge-pg-proxy"),
        }
    )
    .is_ok());
    assert!(build_k3s_process_request(
        &c,
        &K3sRequest::InstallRuntimeBinary {
            artifact: PathBuf::from("rel/forge-pg-proxy"),
            destination: PathBuf::from("/tmp/bad"),
        }
    )
    .is_err());

    for action in [
        UnitAction::Verify(PathBuf::from("/tmp/stage")),
        UnitAction::Reload,
        UnitAction::Start,
        UnitAction::Enable,
        UnitAction::RefreshProxy,
    ] {
        assert!(build_k3s_process_request(&c, &K3sRequest::TcpForwardUnit(action)).is_ok());
    }

    assert!(build_k3s_process_request(
        &c,
        &K3sRequest::SystemctlEnableAndStart {
            service: "k3s".into()
        }
    )
    .is_ok());
    assert!(build_k3s_process_request(
        &c,
        &K3sRequest::SystemctlStatus {
            service: "k3s".into()
        }
    )
    .is_ok());
    assert!(build_k3s_process_request(
        &c,
        &K3sRequest::JournalTail {
            service: "k3s".into(),
            lines: 9999
        }
    )
    .unwrap()
    .argv
    .contains(&"500".into()));
    assert!(build_k3s_process_request(&c, &K3sRequest::KubectlVersion).is_ok());
    assert!(build_k3s_process_request(&c, &K3sRequest::KubectlCurrentContext).is_ok());

    for out in [
        KubectlOutput::Json,
        KubectlOutput::Wide,
        KubectlOutput::Yaml,
        KubectlOutput::Name,
    ] {
        assert!(build_k3s_process_request(
            &c,
            &K3sRequest::KubectlGet {
                resource: "pods".into(),
                namespace: Some("cicd".into()),
                all_namespaces: false,
                selector: Some("app=forge".into()),
                output: Some(out),
            }
        )
        .is_ok());
    }
    assert!(build_k3s_process_request(
        &c,
        &K3sRequest::KubectlGet {
            resource: "nodes".into(),
            namespace: None,
            all_namespaces: true,
            selector: None,
            output: None,
        }
    )
    .unwrap()
    .argv
    .contains(&"-A".into()));
    assert!(build_k3s_process_request(
        &c,
        &K3sRequest::KubectlCreateNamespace {
            namespace: "cicd".into(),
            dry_run_client: true
        }
    )
    .is_ok());
    assert!(build_k3s_process_request(
        &c,
        &K3sRequest::KubectlApplyManifest {
            manifest_yaml: "kind: Namespace\n".into()
        }
    )
    .is_ok());
    assert!(build_k3s_process_request(
        &c,
        &K3sRequest::KubectlApplyManifest {
            manifest_yaml: "   ".into()
        }
    )
    .is_err());
    assert!(build_k3s_process_request(
        &c,
        &K3sRequest::KubectlDeleteNamespace {
            namespace: "cicd".into(),
            wait: false,
            timeout_secs: 1
        }
    )
    .is_ok());
    assert!(build_k3s_process_request(
        &c,
        &K3sRequest::KubectlWait {
            namespace: "cicd".into(),
            target: "pod/a".into(),
            condition: "condition=Ready".into(),
            timeout_secs: 999
        }
    )
    .is_ok());

    assert!(build_k3s_process_request(
        &c,
        &K3sRequest::BuildBaseImage {
            from: format!("docker.io/library/rust@sha256:{digest}"),
            image: "localhost/forge-base:v1".into(),
            workdir: "/app".into(),
            recipe: ImageRecipe::default(),
            stage: PathBuf::from("/tmp/stage"),
        }
    )
    .is_ok());
    assert!(build_k3s_process_request(
        &c,
        &K3sRequest::ExportBaseImage {
            image: "localhost/forge-base:v1".into(),
            stage: PathBuf::from("/tmp/stage")
        }
    )
    .is_ok());
    assert!(build_k3s_process_request(
        &c,
        &K3sRequest::ReadOciEntry {
            archive: PathBuf::from("/tmp/base.oci.tar"),
            entry: "index.json".into()
        }
    )
    .is_ok());
    assert!(build_k3s_process_request(
        &c,
        &K3sRequest::ReadOciEntry {
            archive: PathBuf::from("/tmp/base.oci.tar"),
            entry: format!("blobs/sha256/{digest}")
        }
    )
    .is_ok());
    assert!(build_k3s_process_request(
        &c,
        &K3sRequest::ReadOciEntry {
            archive: PathBuf::from("/tmp/base.oci.tar"),
            entry: "../bad".into()
        }
    )
    .is_err());
    assert!(build_k3s_process_request(
        &c,
        &K3sRequest::PublishOciArchive {
            from: PathBuf::from("/tmp/a.oci.tar"),
            to: PathBuf::from("/tmp/b.oci.tar")
        }
    )
    .is_ok());
    assert!(build_k3s_process_request(
        &c,
        &K3sRequest::ImportOciArchive {
            archive: PathBuf::from("/tmp/a.oci.tar")
        }
    )
    .is_ok());
    assert!(build_k3s_process_request(&c, &K3sRequest::ListLocalOciImages).is_ok());
    assert!(build_k3s_process_request(
        &c,
        &K3sRequest::PinLocalOciImage {
            source: "src:v1".into(),
            reference: "dst:v1".into()
        }
    )
    .is_ok());
    assert!(build_k3s_process_request(
        &c,
        &K3sRequest::WorkspaceAdmissionSmoke {
            pod: "forge-workspace-supervisor-0".into()
        }
    )
    .is_ok());
    assert!(build_k3s_process_request(
        &c,
        &K3sRequest::WorkspaceAdmissionSmoke {
            pod: "other-pod".into()
        }
    )
    .is_err());
    for target in [
        WorkloadLogTarget::Deployment,
        WorkloadLogTarget::Job,
        WorkloadLogTarget::Pod,
    ] {
        assert!(build_k3s_process_request(
            &c,
            &K3sRequest::WorkloadLogs {
                namespace: "cicd".into(),
                release: "hello".into(),
                container: "app".into(),
                target,
                tail_lines: 10,
            }
        )
        .is_ok());
    }
    assert!(build_k3s_process_request(
        &c,
        &K3sRequest::PostgresSchema {
            database: "forge".into(),
            pod: "postgres16-0".into(),
            sql: b"SELECT 1;".to_vec()
        }
    )
    .is_ok());
    assert!(build_k3s_process_request(
        &c,
        &K3sRequest::PostgresSql {
            database: "forge".into(),
            sql: b"SELECT 1;".to_vec()
        }
    )
    .is_ok());
    assert!(build_k3s_process_request(
        &no_kube,
        &K3sRequest::PostgresSql {
            database: "forge".into(),
            sql: b"SELECT 1;".to_vec()
        }
    )
    .is_err());
    assert!(build_k3s_process_request(
        &c,
        &K3sRequest::FetchUrl {
            url: "https://get.k3s.io".into()
        }
    )
    .is_ok());
    assert!(build_k3s_process_request(
        &c,
        &K3sRequest::RunK3sInstaller {
            installer_path: PathBuf::from("/tmp/install.sh"),
            version: Some("v1.31.1+k3s1".into()),
            write_kubeconfig_mode: "600".into(),
            node_name: "mission-control".into()
        }
    )
    .is_ok());
    assert!(build_k3s_process_request(
        &c,
        &K3sRequest::RunK3sInstaller {
            installer_path: PathBuf::from("/tmp/install.sh"),
            version: None,
            write_kubeconfig_mode: "999".into(),
            node_name: "mission-control".into()
        }
    )
    .is_err());
    assert!(build_k3s_process_request(&c, &K3sRequest::AptUpdate).is_ok());
    assert!(build_k3s_process_request(
        &c,
        &K3sRequest::AptInstall {
            packages: vec!["helm".into()]
        }
    )
    .is_ok());
    assert!(build_k3s_process_request(&c, &K3sRequest::AptInstall { packages: vec![] }).is_err());
    assert!(build_k3s_process_request(
        &c,
        &K3sRequest::GpgDearmor {
            armored_key: vec![1, 2]
        }
    )
    .is_ok());
    assert!(build_k3s_process_request(
        &c,
        &K3sRequest::GpgDearmor {
            armored_key: vec![]
        }
    )
    .is_err());
    assert!(build_k3s_process_request(
        &c,
        &K3sRequest::WritePrivilegedFile {
            path: PathBuf::from("/etc/apt/key.gpg"),
            content: vec![1]
        }
    )
    .is_ok());
    assert!(build_k3s_process_request(
        &c,
        &K3sRequest::WritePrivilegedFile {
            path: PathBuf::from("rel/key.gpg"),
            content: vec![1]
        }
    )
    .is_err());
    assert!(build_k3s_process_request(
        &c,
        &K3sRequest::RuntimeReleaseAncestor {
            ancestor: hex.into(),
            candidate: hex.into()
        }
    )
    .is_ok());
}

#[test]
fn helm_args_covers_all_request_variants_and_validations() {
    let hc = helm_cfg();
    let ws = PathBuf::from("/tmp/helm-ws");
    assert_eq!(
        build_helm_process_request(&hc, &HelmRequest::Version)
            .unwrap()
            .argv,
        ["helm", "version"]
    );
    assert!(build_helm_process_request(
        &hc,
        &HelmRequest::RepoAdd {
            name: "balt".into(),
            url: "https://baltocdn.com/helm/stable/debian/".into(),
            workspace: ws.clone()
        }
    )
    .is_ok());
    assert!(build_helm_process_request(
        &hc,
        &HelmRequest::SearchRepo {
            chart: "balt/helm".into(),
            workspace: ws.clone()
        }
    )
    .is_ok());
    assert!(build_helm_process_request(
        &hc,
        &HelmRequest::Pull {
            chart: "balt/helm".into(),
            version: "4.3.0".into(),
            workspace: ws
        }
    )
    .is_ok());
    assert!(build_helm_process_request(
        &hc,
        &HelmRequest::ShowValues {
            chart: PathBuf::from("forge-hello-service")
        }
    )
    .is_ok());
    for mode in [
        HelmInstallMode::Inspect,
        HelmInstallMode::Preflight,
        HelmInstallMode::Apply,
    ] {
        assert!(build_helm_process_request(
            &hc,
            &HelmRequest::Install {
                release: "hello".into(),
                chart: PathBuf::from("forge-hello-service"),
                namespace: "default".into(),
                values_file: Some(PathBuf::from("forge-hello-service/values.yaml")),
                mode,
            }
        )
        .is_ok());
    }
    assert!(build_helm_process_request(
        &hc,
        &HelmRequest::Lint {
            chart_dir: PathBuf::from("forge-hello-service"),
            values_files: vec![PathBuf::from("vals.yaml")]
        }
    )
    .is_ok());
    let mut set_values = BTreeMap::new();
    set_values.insert("replicaCount".into(), "1".into());
    assert!(build_helm_process_request(
        &hc,
        &HelmRequest::Template {
            release: "hello".into(),
            chart_dir: PathBuf::from("forge-hello-service"),
            namespace: "default".into(),
            values_files: vec![],
            set_values: set_values.clone(),
            set_string_values: set_values.clone(),
        }
    )
    .is_ok());
    for dry_run in [true, false] {
        assert!(build_helm_process_request(
            &hc,
            &HelmRequest::UpgradeInstall {
                release: "hello".into(),
                chart_dir: PathBuf::from("forge-hello-service"),
                namespace: "default".into(),
                values_files: vec![],
                set_values: set_values.clone(),
                set_string_values: BTreeMap::new(),
                dry_run,
                atomic: true,
                wait: true,
                timeout_secs: 5,
                create_namespace: true,
            }
        )
        .is_ok());
    }
    let smoke_dir =
        PathBuf::from("/var/lib/forge-provisioning/delivery-ci-results/forge-ci-smoke-chart-1");
    assert!(build_helm_process_request(
        &hc,
        &HelmRequest::RuntimeSmokeTemplate {
            release: "forge-ci-smoke-1".into(),
            chart_dir: smoke_dir.clone(),
            namespace: "forge-ci-smoke-1-fixture".into(),
            values: set_values.clone(),
        }
    )
    .is_ok());
    assert!(build_helm_process_request(
        &hc,
        &HelmRequest::RuntimeSmokeUpgrade {
            release: "forge-ci-smoke-1".into(),
            chart_dir: smoke_dir,
            namespace: "forge-ci-smoke-1-fixture".into(),
            values: set_values,
            dry_run: true,
        }
    )
    .is_ok());
    assert!(build_helm_process_request(
        &hc,
        &HelmRequest::RuntimeSmokeTemplate {
            release: "bad".into(),
            chart_dir: PathBuf::from("/tmp/bad"),
            namespace: "bad".into(),
            values: BTreeMap::new(),
        }
    )
    .is_err());
    assert!(build_helm_process_request(
        &hc,
        &HelmRequest::Uninstall {
            release: "hello".into(),
            namespace: "default".into(),
            ignore_not_found: true,
            wait: true,
            timeout_secs: 30,
        }
    )
    .is_ok());
    assert!(build_helm_process_request(
        &hc,
        &HelmRequest::Status {
            release: "hello".into(),
            namespace: "default".into()
        }
    )
    .is_ok());
    assert!(build_helm_process_request(
        &hc,
        &HelmRequest::List {
            namespace: "default".into()
        }
    )
    .is_ok());
}
