//! Tier 2 component tests (run in `make ci`): exact argv sequences, zero shells,
//! failure/rollback/cleanup guarantees across all k3s and Helm Tasks using Memory & Spy IoClients.

use forge_clients::fs::{FsConfig, FsOps, FsService, MemoryFsClient, SystemFsClient};
use forge_clients::process::boot::memory::MemoryProcessClient;
use forge_clients::process::{
    spy_process, ProcessOps, ProcessService, ProcessSpyRecorder, StdinPolicy,
};
use forge_core::task::Task;
use forge_k8s::config::K8sConfig;
use forge_k8s::error::K8sError;
use forge_k8s::helm::tasks::{
    HelmStatusInput, HelmStatusTask, HelmTemplateInput, HelmTemplateTask, HelmUninstallInput,
    HelmUninstallTask, HelmUpgradeInstallInput, HelmUpgradeInstallTask,
};
use forge_k8s::k3s::postgres_sql::{PostgresRenderTask, PostgresSqlTask};
use forge_k8s::k3s::schema_pipeline::{SchemaAction, SchemaTask};
use forge_k8s::k3s::tasks::{
    HelmInstallCliInput, HelmInstallCliTask, K3sInstallInput, K3sInstallTask, K3sKubeconfigInput,
    K3sKubeconfigTask, K3sNamespacesInput, K3sNamespacesTask, K3sResourcesTask, K3sStatusTask,
    BASELINE_NAMESPACES,
};
use forge_k8s::port::{
    CliHelmClient, CliK3sClient, HttpProbeRequest, MemoryHttpProbeClient, NoopSleeper,
    TcpHttpProbeClient,
};
use forge_k8s::verify::health::{HelmServiceHealthInput, HelmServiceHealthTask};
use forge_k8s::verify::smoke::{LiveK3sSmokeInput, LiveK3sSmokeTask};
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::Arc;
use std::thread;

const SAMPLE_VALID_MANIFEST: &str = r#"
apiVersion: v1
kind: ServiceAccount
metadata:
  name: forge-hello-forge-hello
automountServiceAccountToken: false
---
apiVersion: v1
kind: ConfigMap
metadata:
  name: forge-hello-forge-hello-service-contract
  annotations:
    forge.mission-control/contract-version: "forge-hello-service/v1"
  labels:
    forge.mission-control/contract: service
data:
  contract.yaml: |
    schema_version: "forge-hello-service/v1"
    health:
      enabled: true
      liveness_path: "/healthz"
      readiness_path: "/readyz"
---
apiVersion: apps/v1
kind: Deployment
metadata:
  name: forge-hello-forge-hello
spec:
  template:
    spec:
      automountServiceAccountToken: false
      securityContext:
        runAsNonRoot: true
        seccompProfile:
          type: RuntimeDefault
      containers:
        - name: forge-hello-service
          image: "ghcr.io/homelab-forge/forge-hello-service@sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
          securityContext:
            allowPrivilegeEscalation: false
            readOnlyRootFilesystem: true
            runAsNonRoot: true
          livenessProbe:
            httpGet:
              path: /healthz
          readinessProbe:
            httpGet:
              path: /readyz
          resources:
            requests:
              cpu: 25m
            limits:
              cpu: 200m
---
apiVersion: v1
kind: Service
metadata:
  name: forge-hello-forge-hello
spec:
  type: ClusterIP
---
apiVersion: networking.k8s.io/v1
kind: NetworkPolicy
metadata:
  name: forge-hello-forge-hello
spec:
  podSelector: {}
"#;

fn make_spy_clients(
    config: &K8sConfig,
) -> (
    MemoryProcessClient,
    ProcessSpyRecorder,
    CliK3sClient,
    CliHelmClient,
) {
    let mem = MemoryProcessClient::new();
    let rec = ProcessSpyRecorder::new();
    let spy = spy_process(mem.clone(), rec.clone());
    let proc_ops: Arc<dyn ProcessOps> = Arc::new(ProcessService::from_io(spy));
    let k3s = CliK3sClient::new(config.k3s.clone(), Arc::clone(&proc_ops));
    let helm = CliHelmClient::new(config.helm.clone(), proc_ops);
    (mem, rec, k3s, helm)
}

fn assert_no_shell(rec: &ProcessSpyRecorder) {
    for entry in rec.entries() {
        assert_ne!(
            entry.request.argv[0], "sh",
            "no shell allowed: {:?}",
            entry.request.argv
        );
        assert_ne!(
            entry.request.argv[0], "bash",
            "no shell allowed: {:?}",
            entry.request.argv
        );
    }
}

#[test]
fn macro_declared_schema_render_accounts_for_all_migrations_and_holds_cutover() {
    let (_, requests, k3s, _) = make_spy_clients(&K8sConfig::default());
    let fs = Arc::new(FsService::from_io(SystemFsClient::new(FsConfig::default())));
    let task = SchemaTask::new(k3s, fs);
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../../src/resources/deploy/mission-control/sql");
    let report = task
        .run((root.clone(), SchemaAction::Render("migrate".into())))
        .unwrap();
    let sql = report.sql.unwrap();
    assert!(sql.contains("SET ROLE forge_agent_owner;"));
    assert_eq!(report.postgres_major, 16);
    assert!(sql.contains("pg_advisory_xact_lock(20261111, 1)"));
    assert!(!sql.lines().any(|line| line.starts_with("\\ir")));
    assert!(!sql.contains("\\if :apply_0055"));
    assert_eq!(report.held_migrations, ["0055_pg_proxy_cutover.sql"]);
    let verify = task
        .run((root, SchemaAction::Render("verify-behavior".into())))
        .unwrap();
    let verify = verify.sql.unwrap();
    assert!(verify.contains("WHERE version = 55"));
    assert!(verify.contains("ROLLBACK;"));
    assert!(requests.entries().is_empty());
}

#[test]
fn postgres_schema_render_and_apply_use_the_same_sql() {
    let (process, requests, k3s, _) = make_spy_clients(&K8sConfig::default());
    let fs = MemoryFsClient::new();
    fs.seed_file(
        "/schema.yaml",
        br#"
database: app_db
tables:
  - schema: app
    name: notes
    columns:
      - name: id
        type: bigint
        identity: true
      - name: title
        type: text
        not_null: true
    primary_key: [id]
"#,
    );
    fs.seed_file(
        "/invalid.yaml",
        br#"
tables:
  - name: invalid
    columns:
      - { name: id, type: integer }
    primary_key: [missing]
"#,
    );
    let fs: Arc<dyn FsOps> = Arc::new(FsService::from_io(fs));
    let render = PostgresRenderTask(Arc::clone(&fs));
    let expected = concat!(
        "CREATE TABLE \"app\".\"notes\" (\n",
        "  \"id\" bigint GENERATED BY DEFAULT AS IDENTITY,\n",
        "  \"title\" text NOT NULL,\n",
        "  PRIMARY KEY (\"id\")\n);\n",
    );
    let report = render.run("/schema.yaml".into()).unwrap();
    assert_eq!(report.database, "app_db");
    assert_eq!(report.sql, expected);
    assert!(requests.entries().is_empty());

    let apply = PostgresSqlTask::new(k3s, fs);
    assert!(matches!(
        apply.run("/invalid.yaml".into()),
        Err(K8sError::Validation(_))
    ));
    assert!(requests.entries().is_empty());
    process.push_exit(0, b"CREATE TABLE\n", b"");
    assert_eq!(apply.run("/schema.yaml".into()).unwrap().database, "app_db");
    assert_eq!(
        requests.entries()[0].request.stdin,
        StdinPolicy::Bytes(expected.as_bytes().to_vec())
    );
}

#[test]
fn postgres_sql_sends_yaml_and_plain_sql_to_psql_stdin() {
    let (process, requests, k3s, _) = make_spy_clients(&K8sConfig::default());
    let fs = MemoryFsClient::new();
    fs.seed_file("/ingest.yaml", b"database: app_db\nsql: |\n  SELECT 42;\n");
    fs.seed_file("/ingest.sql", b"SELECT 42;\n");
    fs.seed_file(
        "/invalid.yaml",
        b"database: postgresql://wrong-host/db\nsql: SELECT 42;",
    );
    let task = PostgresSqlTask::new(k3s, Arc::new(FsService::from_io(fs)));

    assert!(matches!(
        task.run("/invalid.yaml".into()),
        Err(K8sError::Validation(_))
    ));
    assert!(requests.entries().is_empty());

    for (path, database) in [("/ingest.yaml", "app_db"), ("/ingest.sql", "homelab")] {
        process.push_exit(0, b"42\n", b"");
        let result = task.run(path.into()).unwrap();
        assert_eq!(result.database, database);
        assert_eq!(result.output, "42\n");
        let entries = requests.entries();
        let request = &entries.last().unwrap().request;
        assert_eq!(request.stdin, StdinPolicy::Bytes(b"SELECT 42;\n".to_vec()));
        assert!(request.argv.windows(7).any(|args| args
            == [
                "exec",
                "--namespace",
                "database",
                "postgres-0",
                "--container=postgres",
                "--stdin",
                "--"
            ]));
        assert!(request
            .argv
            .iter()
            .any(|arg| arg == "--host=/var/run/postgresql"));
        assert_eq!(
            &request.argv[request.argv.len() - 4..],
            [
                format!("--dbname={database}"),
                "--set=ON_ERROR_STOP=1".into(),
                "--single-transaction".into(),
                "--file=-".into(),
            ]
        );
    }
    process.push_exit(3, b"", b"division by zero");
    assert!(matches!(
        task.run("/ingest.sql".into()),
        Err(K8sError::CommandFailed { exit_code: 3, .. })
    ));
}

#[test]
fn k3s_install_fresh_and_idempotent_and_timeout_paths() {
    let mut cfg = K8sConfig::default();
    cfg.k3s.max_readiness_attempts = 2;

    // 1. Missing /mnt/data fails closed without running curl.
    let (mem, rec, k3s, _) = make_spy_clients(&cfg);
    let fs_empty = MemoryFsClient::new();
    let fs_ops: Arc<dyn FsOps> = Arc::new(FsService::from_io(fs_empty));
    mem.push_exit(0, b"mission-control\n", b""); // hostname
    let err = K3sInstallTask::with_sleeper(cfg.k3s.clone(), k3s, fs_ops, Arc::new(NoopSleeper))
        .run(K3sInstallInput::default())
        .unwrap_err();
    assert!(matches!(err, K8sError::NotReady(_)));
    assert_eq!(rec.entries().len(), 1);

    // 2. An existing installation skips download and checks the configured node.
    let (mem, rec, k3s, _) = make_spy_clients(&cfg);
    let fs_installed = MemoryFsClient::new();
    fs_installed.seed_dir("/mnt/data");
    fs_installed.seed_executable("k3s", "/usr/local/bin/k3s");
    let fs_ops: Arc<dyn FsOps> = Arc::new(FsService::from_io(fs_installed));
    mem.push_exit(0, b"mission-control\n", b"");
    mem.push_exit(0, b"k3s version v1.35.1+k3s1\n", b"");
    mem.push_exit(0, b"active", b""); // systemctl status k3s
    mem.push_exit(0, r#"{"items":[{"metadata":{"name":"mission-control"},"status":{"conditions":[{"type":"Ready","status":"True"}]}}]}"#, b"");
    let report = K3sInstallTask::with_sleeper(cfg.k3s.clone(), k3s, fs_ops, Arc::new(NoopSleeper))
        .run(K3sInstallInput::default())
        .unwrap();
    assert!(report.already_installed);
    assert_eq!(report.ready_attempts, 1);
    assert_eq!(rec.entries().len(), 4);
    assert_no_shell(&rec);

    // 3. Fresh install polls until Ready without shell pipelines.
    let (mem, rec, k3s, _) = make_spy_clients(&cfg);
    let fs_fresh = MemoryFsClient::new();
    fs_fresh.seed_dir("/mnt/data");
    let fs_ops: Arc<dyn FsOps> = Arc::new(FsService::from_io(fs_fresh.clone()));
    mem.push_exit(0, b"mission-control\n", b""); // hostname
    mem.push_exit(0, b"#!/installer\n", b""); // curl -fsSL
    mem.push_exit(0, b"", b""); // sudo -n /bin/sh installer server ...
    mem.push_exit(0, b"", b""); // sudo -n systemctl enable --now k3s
    mem.push_exit(0, r#"{"items":[{"metadata":{"name":"other-node"},"status":{"conditions":[{"type":"Ready","status":"True"}]}}]}"#, b"");
    mem.push_exit(0, r#"{"items":[{"metadata":{"name":"mission-control"},"status":{"conditions":[{"type":"Ready","status":"True"}]}}]}"#, b"");
    mem.push_exit(0, b"k3s version v1.35.1+k3s1\n", b"");
    let report = K3sInstallTask::with_sleeper(
        cfg.k3s.clone(),
        k3s,
        Arc::clone(&fs_ops),
        Arc::new(NoopSleeper),
    )
    .run(K3sInstallInput {
        installer_sha256: Some(
            "803a074ba6f8c7e9baed9c5af50666897e1a71b1c34fef546fbe064f98b953a5".into(),
        ),
        version: Some("v1.35.1+k3s1".into()),
        ..K3sInstallInput::default()
    })
    .unwrap();
    assert!(!report.already_installed);
    assert_eq!(report.ready_attempts, 2);
    assert_eq!(
        rec.entries()[2].request.argv[..5],
        [
            "sudo",
            "-n",
            "INSTALL_K3S_VERSION=v1.35.1+k3s1",
            "/bin/sh",
            "--"
        ]
    );
    assert!(fs_ops
        .read_bytes(PathBuf::from("/tmp/forge-k3s-installer"))
        .is_ok());
    assert_no_shell(&rec);

    // 4. A binary without a unit retries installation and reports a readiness timeout.
    let (mem, rec, k3s, _) = make_spy_clients(&cfg);
    let fs_timeout = MemoryFsClient::new();
    fs_timeout.seed_dir("/mnt/data");
    fs_timeout.seed_executable("k3s", "/usr/local/bin/k3s");
    let fs_ops: Arc<dyn FsOps> = Arc::new(FsService::from_io(fs_timeout));
    mem.push_exit(0, b"mission-control\n", b"");
    mem.push_exit(0, b"k3s version v1.35.1+k3s1\n", b"");
    mem.push_exit(4, b"", b"Unit k3s.service could not be found.");
    mem.push_exit(0, b"installer", b"");
    mem.push_exit(0, b"", b"");
    mem.push_exit(0, b"", b"");
    mem.push_exit(0, r#"{"items":[]}"#, b"");
    mem.push_exit(0, r#"{"items":[]}"#, b"");
    mem.push_exit(0, b"journal-line-1\n", b"");
    let err = K3sInstallTask::with_sleeper(cfg.k3s.clone(), k3s, fs_ops, Arc::new(NoopSleeper))
        .run(K3sInstallInput::default())
        .unwrap_err();
    assert!(matches!(err, K8sError::NotReady(msg) if msg.contains("journal-line-1")));
    assert_eq!(rec.entries()[3].request.argv[0], "curl");
    assert_no_shell(&rec);
}

#[test]
fn k3s_install_rejects_a_checksum_mismatch_before_execution() {
    let cfg = K8sConfig::default();
    let (mem, rec, k3s, _) = make_spy_clients(&cfg);
    let fs = MemoryFsClient::new();
    fs.seed_dir("/mnt/data");
    let fs_ops: Arc<dyn FsOps> = Arc::new(FsService::from_io(fs));
    mem.push_exit(0, b"mission-control\n", b"");
    mem.push_exit(0, b"unexpected installer content", b"");
    let input = K3sInstallInput {
        installer_sha256: Some("0".repeat(64)),
        ..K3sInstallInput::default()
    };
    let err = K3sInstallTask::with_sleeper(cfg.k3s, k3s, fs_ops, Arc::new(NoopSleeper))
        .run(input)
        .unwrap_err();
    assert!(matches!(err, K8sError::Validation(msg) if msg.contains("sha256 mismatch")));
    assert_eq!(rec.entries().len(), 2);
}

#[test]
fn helm_install_cli_kubeconfig_namespaces_status_and_resources_work_without_shell() {
    let cfg = K8sConfig::default();

    // install-helm behavioral port
    let (mem, rec, k3s, helm) = make_spy_clients(&cfg);
    mem.push_exit(0, b"mission-control\n", b""); // hostname
    mem.push_exit(0, b"", b""); // apt update
    mem.push_exit(0, b"", b""); // apt install prereqs
    mem.push_exit(0, b"ARMORED-GPG", b""); // curl gpgkey
    mem.push_exit(0, b"DEARMORED-BYTES", b""); // gpg --dearmor (stdin=ARMORED-GPG)
    mem.push_exit(0, b"", b""); // sudo -n tee keyring
    mem.push_exit(0, b"", b""); // sudo -n tee apt list
    mem.push_exit(0, b"", b""); // apt update
    mem.push_exit(0, b"", b""); // apt install helm
    mem.push_exit(0, b"v3.20.0\n", b""); // helm version
    let install_report = HelmInstallCliTask::new(k3s.clone(), helm)
        .run(HelmInstallCliInput::default())
        .unwrap();
    assert_eq!(install_report.helm_version, "v3.20.0");
    assert_no_shell(&rec);
    assert_eq!(
        rec.entries()[4].request.stdin,
        StdinPolicy::Bytes(b"ARMORED-GPG".to_vec())
    );
    assert_eq!(
        rec.entries()[5].request.stdin,
        StdinPolicy::Bytes(b"DEARMORED-BYTES".to_vec())
    );

    // kubeconfig behavioral port
    let (mem, rec, k3s, _) = make_spy_clients(&cfg);
    let fs_mem = MemoryFsClient::new();
    fs_mem.seed_file(
        "/etc/rancher/k3s/k3s.yaml",
        b"clusters:\n- cluster:\n    server: https://127.0.0.1:6443\n",
    );
    let fs_ops: Arc<dyn FsOps> = Arc::new(FsService::from_io(fs_mem));
    mem.push_exit(0, b"mission-control\n", b"");
    let kc = K3sKubeconfigTask::new(k3s, fs_ops)
        .run(K3sKubeconfigInput {
            source_path: PathBuf::from("/etc/rancher/k3s/k3s.yaml"),
            api_host: "192.168.4.142".into(),
        })
        .unwrap();
    assert!(kc.kubeconfig_yaml.contains("https://192.168.4.142:6443"));
    assert_no_shell(&rec);

    // namespaces behavioral port
    let (mem, rec, k3s, _) = make_spy_clients(&cfg);
    mem.push_exit(0, b"mission-control\n", b"");
    for ns in BASELINE_NAMESPACES {
        mem.push_exit(
            0,
            format!("apiVersion: v1\nkind: Namespace\nmetadata:\n  name: {ns}\n"),
            b"",
        );
        mem.push_exit(0, b"namespace created\n", b"");
    }
    mem.push_exit(
        0,
        r#"{"items":[{"metadata":{"name":"mission-control"}},{"metadata":{"name":"queue"}}]}"#,
        b"",
    );
    let ns_report = K3sNamespacesTask::new(k3s.clone())
        .run(K3sNamespacesInput::default())
        .unwrap();
    assert_eq!(ns_report.applied.len(), BASELINE_NAMESPACES.len());
    assert_no_shell(&rec);

    // status + resources
    let (mem, _, k3s, _) = make_spy_clients(&cfg);
    mem.push_exit(0, b"mission-control\n", b"");
    mem.push_exit(0, b"active (running)", b"");
    mem.push_exit(0, b"mission-control Ready", b"");
    mem.push_exit(0, b"k3s version v1.35.1", b"");
    let status = K3sStatusTask::new(k3s).run(()).unwrap();
    assert!(status.kubectl_available && status.k3s_available);

    let (mem, _, k3s, _) = make_spy_clients(&cfg);
    mem.push_exit(0, b"mission-control\n", b"");
    mem.push_exit(0, b"nodes", b"");
    mem.push_exit(0, b"namespaces", b"");
    mem.push_exit(0, b"local-path", b"");
    mem.push_exit(0, b"pods", b"");
    mem.push_exit(0, b"svc", b"");
    let res = K3sResourcesTask::new(k3s).run(()).unwrap();
    assert_eq!(res.storage_classes, "local-path");
}

#[test]
fn helm_upgrade_install_enforces_dry_run_preflight_and_aborts_before_mutation() {
    let cfg = K8sConfig::default();

    // Preflight fails -> real apply MUST NEVER be invoked.
    let (mem, rec, _, helm) = make_spy_clients(&cfg);
    mem.push_exit(1, b"", b"rendered invalid chart");
    let err = HelmUpgradeInstallTask::new(cfg.helm.clone(), helm)
        .run(HelmUpgradeInstallInput {
            release: "forge-hello".into(),
            chart_dir: PathBuf::from("forge-hello"),
            namespace: "mission-control".into(),
            values_files: vec![],
            set_values: BTreeMap::new(),
            set_string_values: BTreeMap::new(),
            dry_run: false,
            atomic: true,
            wait: true,
            timeout_secs: 60,
            create_namespace: false,
        })
        .unwrap_err();
    assert!(matches!(err, K8sError::CommandFailed { .. }));
    assert_eq!(rec.entries().len(), 1);
    assert!(rec.entries()[0]
        .request
        .argv
        .contains(&"--dry-run=server".to_string()));

    // Preflight passes -> real apply follows, plus template, status, uninstall work.
    let (mem, rec, _, helm) = make_spy_clients(&cfg);
    mem.push_exit(0, b"dry-run ok", b"");
    mem.push_exit(0, br#"{"manifest":""}"#, b"");
    mem.push_exit(0, b"deployed rev 1", b"");
    let up = HelmUpgradeInstallTask::new(cfg.helm.clone(), helm.clone())
        .run(HelmUpgradeInstallInput {
            release: "forge-hello".into(),
            chart_dir: PathBuf::from("forge-hello"),
            namespace: "mission-control".into(),
            values_files: vec![],
            set_values: BTreeMap::new(),
            set_string_values: BTreeMap::new(),
            dry_run: false,
            atomic: true,
            wait: true,
            timeout_secs: 60,
            create_namespace: false,
        })
        .unwrap();
    assert!(up.preflight_executed && !up.dry_run_only);
    assert_eq!(rec.entries().len(), 3);
    assert!(rec.entries()[0]
        .request
        .argv
        .contains(&"--dry-run=server".to_string()));
    assert!(!rec.entries()[2]
        .request
        .argv
        .contains(&"--dry-run=server".to_string()));

    assert!(rec.entries()[2]
        .request
        .argv
        .iter()
        .any(|arg| arg == "--rollback-on-failure"));

    mem.push_exit(0, SAMPLE_VALID_MANIFEST, b"");
    let tmpl = HelmTemplateTask::new(cfg.helm.clone(), helm.clone())
        .run(HelmTemplateInput {
            release: "forge-hello".into(),
            chart_dir: PathBuf::from("forge-hello"),
            namespace: "mission-control".into(),
            values_files: vec![],
            set_values: BTreeMap::new(),
            set_string_values: BTreeMap::new(),
        })
        .unwrap();
    assert_eq!(tmpl.document_count, 5);

    mem.push_exit(0, r#"{"name":"forge-hello","namespace":"mission-control","version":1,"info":{"status":"deployed"}}"#, b"");
    let st = HelmStatusTask::new(helm.clone())
        .run(HelmStatusInput {
            release: "forge-hello".into(),
            namespace: "mission-control".into(),
        })
        .unwrap();
    assert_eq!(st.status, "deployed");

    mem.push_exit(0, b"release uninstalled", b"");
    let un = HelmUninstallTask::new(helm)
        .run(HelmUninstallInput {
            release: "forge-hello".into(),
            namespace: "mission-control".into(),
            ignore_not_found: true,
            wait: true,
            timeout_secs: 60,
        })
        .unwrap();
    assert_eq!(un.release, "forge-hello");
}

fn push_healthy_service_checks(mem: &MemoryProcessClient) {
    mem.push_exit(0, r#"{"name":"hello-smoke","namespace":"forge-hello-smoke-1","version":1,"info":{"status":"deployed"}}"#, b"");
    mem.push_exit(0, b"default\n", b"");
    mem.push_exit(0, r#"{"items":[{"metadata":{"name":"hello-smoke-forge-hello","generation":1},"spec":{"replicas":1},"status":{"observedGeneration":1,"availableReplicas":1,"updatedReplicas":1}}]}"#, b"");
    mem.push_exit(0, r#"{"items":[{"metadata":{"name":"hello-smoke-forge-hello-abc"},"status":{"phase":"Running","containerStatuses":[{"ready":true,"restartCount":0}]}}]}"#, b"");
    mem.push_exit(0, r#"{"items":[{"metadata":{"name":"hello-smoke-forge-hello"},"spec":{"type":"ClusterIP","clusterIP":"10.43.0.10","ports":[{"port":80}]}}]}"#, b"");
    mem.push_exit(0, r#"{"items":[{"metadata":{"name":"hello-smoke-forge-hello"},"subsets":[{"addresses":[{"ip":"10.42.0.9"}]}]}]}"#, b"");
    mem.push_exit(0, r#"{"items":[{"metadata":{"name":"hello-smoke-forge-hello-service-contract","labels":{"forge.mission-control/contract":"service"},"annotations":{"forge.mission-control/contract-version":"forge-hello-service/v1"}},"data":{"contract.yaml":"schema_version: forge-hello-service/v1"}}]}"#, b"");
}

#[test]
fn service_health_and_gated_live_smoke_prove_receipts_and_fail_closed_cleanup() {
    let cfg = K8sConfig::default();

    // 1. LiveK3sSmokeTask fails closed before touching any port when opt_in_live_cluster = false.
    let (_, rec, k3s, helm) = make_spy_clients(&cfg);
    let http = MemoryHttpProbeClient::new();
    let fs_mem = MemoryFsClient::new();
    let fs_ops: Arc<dyn FsOps> = Arc::new(FsService::from_io(fs_mem));
    let smoke_input = LiveK3sSmokeInput {
        opt_in_live_cluster: false,
        release: "hello-smoke".into(),
        namespace: "forge-hello-smoke-1".into(),
        chart_dir: PathBuf::from("forge-hello"),
        values_files: vec![],
        set_values: BTreeMap::new(),
        set_string_values: BTreeMap::new(),
        probe_host: "127.0.0.1".into(),
        probe_port: 8080,
        probe_timeout_ms: 1000,
        wait_timeout_secs: 60,
        require_network_policy: true,
        keep_namespace: false,
        receipt_output_path: Some(PathBuf::from("/tmp/smoke-receipt.json")),
    };
    let err = LiveK3sSmokeTask::new(cfg.helm.clone(), k3s, helm, http, fs_ops)
        .run(smoke_input.clone())
        .unwrap_err();
    assert!(matches!(err, K8sError::Admission(_)));
    assert!(rec.entries().is_empty());

    // 2. Opt-in happy path runs contract -> nodes -> ns -> dry-run/install -> wait -> probes -> health -> receipt -> cleanup.
    let (mem, rec, k3s, helm) = make_spy_clients(&cfg);
    let http = MemoryHttpProbeClient::new();
    let fs_mem = MemoryFsClient::new();
    let fs_ops: Arc<dyn FsOps> = Arc::new(FsService::from_io(fs_mem.clone()));
    mem.push_exit(0, b"lint ok", b""); // helm lint
    mem.push_exit(0, SAMPLE_VALID_MANIFEST, b""); // helm template
    mem.push_exit(0, r#"{"items":[{"metadata":{"name":"mission-control"},"status":{"conditions":[{"type":"Ready","status":"True"}]}}]}"#, b""); // get nodes
    mem.push_exit(0, b"namespace/forge-hello-smoke-1 created", b""); // create ns
    mem.push_exit(0, b"dry-run ok", b""); // upgrade --dry-run
    mem.push_exit(0, br#"{"manifest":""}"#, b""); // inspect upgrade strategy
    mem.push_exit(0, b"deployed", b""); // upgrade
    mem.push_exit(0, b"condition met", b""); // kubectl wait
    push_healthy_service_checks(&mem);
    mem.push_exit(0, b"uninstalled", b""); // helm uninstall
    mem.push_exit(0, b"deleted", b""); // delete ns

    http.push_ok(200, r#"{"status":"alive"}"#);
    http.push_ok(200, r#"{"status":"ready"}"#);
    http.push_ok(
        200,
        r#"{"service":"forge-hello-service","version":"0.1.0","release_id":"rel-1","status":"ok"}"#,
    );

    let mut opt_in = smoke_input.clone();
    opt_in.opt_in_live_cluster = true;
    let report = LiveK3sSmokeTask::new(
        cfg.helm.clone(),
        k3s,
        helm,
        http.clone(),
        Arc::clone(&fs_ops),
    )
    .run(opt_in.clone())
    .unwrap();
    assert!(report.cleanup_confirmed);
    assert_eq!(report.hello_status, "ok");
    assert_eq!(report.health_report.health.status, "healthy");
    assert_eq!(http.recorded_requests().len(), 3);
    assert!(fs_ops
        .read_bytes(PathBuf::from("/tmp/smoke-receipt.json"))
        .is_ok());
    assert_no_shell(&rec);

    // 3. Probe failure STILL triggers guaranteed uninstall + delete namespace before returning error.
    let (mem, rec, k3s, helm) = make_spy_clients(&cfg);
    let http = MemoryHttpProbeClient::new();
    let fs_ops: Arc<dyn FsOps> = Arc::new(FsService::from_io(MemoryFsClient::new()));
    mem.push_exit(0, b"lint ok", b"");
    mem.push_exit(0, SAMPLE_VALID_MANIFEST, b"");
    mem.push_exit(0, r#"{"items":[{"metadata":{"name":"mission-control"},"status":{"conditions":[{"type":"Ready","status":"True"}]}}]}"#, b"");
    mem.push_exit(0, b"created", b"");
    mem.push_exit(0, b"dry-run ok", b"");
    mem.push_exit(0, br#"{"manifest":""}"#, b""); // inspect upgrade strategy
    mem.push_exit(0, b"deployed", b"");
    mem.push_exit(0, b"condition met", b"");
    http.push_ok(503, r#"{"status":"not_ready"}"#); // /healthz fails!
    mem.push_exit(0, b"uninstalled", b""); // cleanup still runs!
    mem.push_exit(0, b"deleted", b"");
    let err = LiveK3sSmokeTask::new(cfg.helm.clone(), k3s, helm, http, fs_ops)
        .run(opt_in.clone())
        .unwrap_err();
    assert!(matches!(err, K8sError::HttpProbe(_)));
    let entries = rec.entries();
    assert_eq!(
        entries.last().unwrap().request.argv[1..4],
        [
            "--kubeconfig",
            "/etc/rancher/k3s/k3s.yaml",
            "--request-timeout=10s"
        ]
    );
    assert!(entries
        .last()
        .unwrap()
        .request
        .argv
        .contains(&"delete".to_string()));

    // 4. Cleanup failure fails closed with CleanupFailed even when probes passed.
    let (mem, _, k3s, helm) = make_spy_clients(&cfg);
    let http = MemoryHttpProbeClient::new();
    let fs_ops: Arc<dyn FsOps> = Arc::new(FsService::from_io(MemoryFsClient::new()));
    mem.push_exit(0, b"lint ok", b"");
    mem.push_exit(0, SAMPLE_VALID_MANIFEST, b"");
    mem.push_exit(0, r#"{"items":[{"metadata":{"name":"mission-control"},"status":{"conditions":[{"type":"Ready","status":"True"}]}}]}"#, b"");
    mem.push_exit(0, b"created", b"");
    mem.push_exit(0, b"dry-run ok", b"");
    mem.push_exit(0, br#"{"manifest":""}"#, b""); // inspect upgrade strategy
    mem.push_exit(0, b"deployed", b"");
    mem.push_exit(0, b"condition met", b"");
    push_healthy_service_checks(&mem);
    mem.push_exit(0, b"uninstalled", b"");
    mem.push_exit(1, b"", b"namespace stuck terminating"); // delete fails!
    http.push_ok(200, r#"{"status":"alive"}"#);
    http.push_ok(200, r#"{"status":"ready"}"#);
    http.push_ok(200, r#"{"service":"forge-hello-service","status":"ok"}"#);
    let err = LiveK3sSmokeTask::new(cfg.helm.clone(), k3s, helm, http, fs_ops)
        .run(opt_in)
        .unwrap_err();
    assert!(matches!(err, K8sError::CleanupFailed(_)));

    // 5. Standalone read-only degraded health verdict check.
    let (mem, _, k3s, helm) = make_spy_clients(&cfg);
    mem.push_exit(0, r#"{"name":"hello-smoke","namespace":"mission-control","version":1,"info":{"status":"deployed"}}"#, b"");
    mem.push_exit(0, b"default\n", b"");
    mem.push_exit(0, r#"{"items":[]}"#, b"");
    mem.push_exit(0, r#"{"items":[]}"#, b"");
    mem.push_exit(0, r#"{"items":[]}"#, b"");
    mem.push_exit(0, r#"{"items":[]}"#, b"");
    mem.push_exit(0, r#"{"items":[]}"#, b"");
    let degraded = HelmServiceHealthTask::new(helm, k3s)
        .run(HelmServiceHealthInput {
            release: "hello-smoke".into(),
            namespace: "mission-control".into(),
            label_selector: None,
        })
        .unwrap();
    assert_eq!(degraded.health.status, "degraded");
    assert!(degraded
        .health
        .failed_checks
        .contains(&"contract/missing-configmap".to_string()));
}

#[test]
fn tcp_http_probe_client_reads_real_loopback_http_response() {
    use forge_core::io_client::IoClient;

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut buf = [0u8; 512];
        let _ = stream.read(&mut buf).unwrap();
        stream
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 15\r\nConnection: close\r\n\r\n{\"status\":\"ok\"}")
            .unwrap();
    });

    let resp = TcpHttpProbeClient::new()
        .execute(HttpProbeRequest {
            host: "127.0.0.1".into(),
            port: addr.port(),
            path: "/hello".into(),
            timeout_ms: 2_000,
        })
        .unwrap();
    assert_eq!(resp.status_code, 200);
    assert_eq!(resp.body, "{\"status\":\"ok\"}");
    handle.join().unwrap();
}

#[test]
fn failed_migration_preflight_withholds_apply_grants_and_service_changes() {
    let (process, requests, k3s, _) = make_spy_clients(&K8sConfig::default());
    let task = SchemaTask::new(
        k3s,
        Arc::new(FsService::from_io(SystemFsClient::new(FsConfig::default()))),
    );
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../../src/resources/deploy/mission-control/sql");
    let preview = task
        .run((root.clone(), SchemaAction::Render("preflight".into())))
        .unwrap();
    let migrate = task
        .run((root.clone(), SchemaAction::Render("migrate".into())))
        .unwrap()
        .sql
        .unwrap();
    let preview = preview.sql.unwrap();
    let marker = "\\set forge_schema_preflight on\n";
    let (_, migration) = preview.split_once(marker).unwrap();
    assert!(
        migrate.contains(migration),
        "preflight and apply must execute the same migration bytes"
    );
    assert!(
        migration.contains("SET LOCAL lock_timeout")
            && migration.contains("ROLLBACK;\n\\else\nCOMMIT;")
    );
    assert!(requests.entries().is_empty());
    process.push_exit(0, b"existing database", b"");
    process.push_exit(3, b"", b"lock timeout");
    let result = task.run((
        root,
        SchemaAction::Apply {
            pod: "postgres-0".into(),
        },
    ));
    assert!(
        matches!(result,Err(K8sError::CommandFailed{ref command,..}) if command=="schema phase preflight"),
        "{result:?}"
    );
    let calls = requests.entries();
    assert_eq!(calls.len(), 2);
    assert_eq!(
        calls[1].request.stdin,
        StdinPolicy::Bytes(preview.into_bytes())
    );
}

#[test]
fn helm_upgrade_prepatches_only_a_live_rolling_update_deployment() {
    let mut cfg = K8sConfig::default();
    cfg.helm.kubeconfig_path = Some(PathBuf::from("/etc/forge/test-kubeconfig"));
    cfg.helm.kube_context = Some("fixture".into());
    for (live_strategy, owner, expected_patch, patch_succeeds) in [
        (Some("RollingUpdate"), "forge-pg-proxy", true, true),
        (Some("Recreate"), "forge-pg-proxy", false, true),
        (None, "forge-pg-proxy", false, true),
        (Some("RollingUpdate"), "different-release", false, true),
        (Some("RollingUpdate"), "forge-pg-proxy", true, false),
    ] {
        let (mem, rec, _, helm) = make_spy_clients(&cfg);
        let rendered = serde_json::json!({"manifest": r#"
apiVersion: apps/v1
kind: Deployment
metadata:
  name: forge-pg-proxy
spec:
  strategy:
    type: Recreate
"#});
        let live = serde_json::json!({
            "metadata": {
                "resourceVersion": "42",
                "annotations": {
                    "meta.helm.sh/release-name": owner,
                    "meta.helm.sh/release-namespace": "database"
                },
            },
            "spec": {"strategy": {"type": live_strategy}},
        });
        mem.push_exit(0, b"preflight ok", b"");
        mem.push_exit(0, rendered.to_string().as_bytes(), b"");
        let lookup_output = live_strategy.map(|_| live.to_string()).unwrap_or_default();
        mem.push_exit(0, lookup_output.as_bytes(), b"");
        if expected_patch {
            if patch_succeeds {
                mem.push_exit(0, b"patched", b"");
            } else {
                mem.push_exit(1, b"", b"resource version conflict");
            }
        }
        if patch_succeeds {
            mem.push_exit(0, b"deployed", b"");
        }

        let output =
            HelmUpgradeInstallTask::new(cfg.helm.clone(), helm).run(HelmUpgradeInstallInput {
                release: "forge-pg-proxy".into(),
                chart_dir: PathBuf::from("forge-runtime"),
                namespace: "database".into(),
                values_files: vec![],
                set_values: BTreeMap::new(),
                set_string_values: BTreeMap::new(),
                dry_run: false,
                atomic: false,
                wait: false,
                timeout_secs: 60,
                create_namespace: false,
            });
        let entries = rec.entries();
        assert_eq!(
            entries.len(),
            3 + usize::from(expected_patch) + usize::from(patch_succeeds)
        );
        let inspection = &entries[1].request.argv;
        assert!(inspection.iter().any(|arg| arg == "--dry-run=server"));
        assert!(inspection.iter().any(|arg| arg == "--hide-secret"));
        assert!(inspection.ends_with(&["--output".into(), "json".into()]));
        assert!(entries[2].request.argv.iter().any(|arg| arg == "get"));
        if expected_patch {
            let argv = &entries[3].request.argv;
            assert!(argv.windows(4).any(|args| {
                args == ["patch", "deployment.apps", "forge-pg-proxy", "--type=merge"]
            }));
            assert!(argv
                .windows(2)
                .any(|args| { args == ["--kubeconfig", "/etc/forge/test-kubeconfig"] }));
            assert!(argv.windows(2).any(|args| args == ["--context", "fixture"]));
            let patch: serde_json::Value = serde_json::from_str(argv.last().unwrap()).unwrap();
            assert_eq!(
                patch,
                serde_json::json!({
                    "metadata": {"resourceVersion": "42"},
                    "spec": {"strategy": {"type": "Recreate", "rollingUpdate": null}},
                })
            );
        }
        if !patch_succeeds {
            assert!(output
                .unwrap_err()
                .to_string()
                .contains("resource version conflict"));
            continue;
        }
        assert_eq!(output.unwrap().output, "deployed");
        let upgrade = &entries.last().unwrap().request.argv;
        assert_eq!(upgrade[0], "helm");
        assert!(upgrade
            .windows(3)
            .any(|args| args == ["upgrade", "--install", "forge-pg-proxy"]));
        assert!(!upgrade.iter().any(|arg| arg.starts_with("--dry-run")));
    }
}
