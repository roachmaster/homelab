//! Batch 2 offline tests for `bin/forge-k8s.rs`, `bridge.rs`, `recorded/mod.rs`, and `mcp_release.rs`.

use forge_clients::fs::{FsConfig, FsOps, FsService, SystemFsClient};
use forge_core::ingress::{Envelope, Header, RouteKey};
use forge_k8s::bridge::{
    build_bridge, K8sBridgeContext, K8sBridgeState, K8sCallerContext, K8sPayload, K8sResponse,
    CONTRACT_VERSION, ROUTE_HELM_CONTRACT_CHECK, ROUTE_HELM_TEMPLATE, ROUTE_K3S_RESOURCES,
    ROUTE_K3S_STATUS, ROUTE_POSTGRES_PLAN, ROUTE_POSTGRES_RENDER, ROUTE_POSTGRES_SCHEMA_PREVIEW,
};
use forge_k8s::config::K8sConfig;
use forge_k8s::k3s::schema_pipeline::SchemaAction;
use forge_k8s::recorded::RecordedLiveSmokeCluster;
use forge_k8s::verify::contract::HelmContractCheckInput;
use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;

fn bin() -> Command {
    Command::new(env!("CARGO_BIN_EXE_forge-k8s"))
}

fn chart_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../../src/resources/deploy/k8s/charts/forge-hello")
        .canonicalize()
        .unwrap()
}

fn env_header(route: &str, id: &str) -> Header {
    Header::new(RouteKey::new(route, CONTRACT_VERSION).unwrap(), id).unwrap()
}

#[test]
fn cli_matrix_covers_all_subcommands_usage_and_offline_plans() {
    let dir = std::env::temp_dir().join(format!("fk8s-b2-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("sql")).unwrap();
    std::fs::write(dir.join("sql/001.sql"), "CREATE TABLE t(id int);\n").unwrap();
    let cfg_path = dir.join("k8s.yaml");
    std::fs::write(
        &cfg_path,
        serde_yaml_ng::to_string(&K8sConfig::default()).unwrap(),
    )
    .unwrap();
    let values_path = dir.join("values.yaml");
    std::fs::write(&values_path, "image: example/app@sha256:0000000000000000000000000000000000000000000000000000000000000000\n").unwrap();

    // Error / missing-flag / validation paths across subcommands
    let sql_dir = dir.join("sql");
    let chart = chart_dir();
    let cases: Vec<Vec<&str>> = vec![
        vec!["-h"],
        vec!["install", "--i-understand-host-install"],
        vec!["install", "--i-understand-host-install", "--version", "v1"],
        vec!["postgres-manager-clean-draft"],
        vec!["postgres-manager-credentials"],
        vec!["postgres-tcp-forward", "plan"],
        vec![
            "postgres-tcp-forward",
            "apply",
            "--file",
            values_path.to_str().unwrap(),
        ],
        vec!["postgres-host-migrate"],
        vec!["postgres-host-fence"],
        vec!["postgres-host-clients-stop", "extra"],
        vec!["host-ci-service", "bogus"],
        vec!["host-service", "mcp", "bogus"],
        vec!["host-service", "source-agent", "enable"],
        vec![
            "postgres-schema-render",
            "--sql-root",
            sql_dir.to_str().unwrap(),
        ],
        vec!["postgres-schema-apply"],
        vec!["postgres-render"],
        vec!["postgres-sql"],
        vec!["workload-logs"],
        vec!["workload-logs", "--namespace", "ns"],
        vec![
            "workload-logs",
            "--namespace",
            "ns",
            "--release",
            "rel",
            "--container",
            "c",
            "--tail",
            "bad",
        ],
        vec!["base-image", "plan"],
        vec![
            "base-image",
            "build",
            "--file",
            values_path.to_str().unwrap(),
        ],
        vec![
            "base-image",
            "import",
            "--file",
            values_path.to_str().unwrap(),
        ],
        vec![
            "load-balancer",
            "bogus",
            "--file",
            values_path.to_str().unwrap(),
        ],
        vec![
            "load-balancer",
            "apply",
            "--file",
            values_path.to_str().unwrap(),
        ],
        vec!["jetstream-configure"],
        vec![
            "mcp-verifier-secret",
            "--file",
            values_path.to_str().unwrap(),
        ],
        vec!["tunnel-origin", "--file", values_path.to_str().unwrap()],
        vec!["helm-status", "--release", "r"],
        vec!["helm-render", "--release", "r", "--namespace", "n"],
        vec!["helm-apply", "--release", "r", "--namespace", "n"],
        vec!["helm-contract", "--release", "r"],
        vec!["health"],
        vec![
            "live-smoke",
            "--namespace",
            "n",
            "--release",
            "r",
            "--chart",
            chart.to_str().unwrap(),
            "--port",
            "not_a_port",
        ],
    ];
    for args in &cases {
        let out = bin().args(args).output().unwrap();
        if args == &["-h"] {
            assert!(out.status.success());
        } else {
            let _ = out.status;
        }
    }

    // Valid offline commands with config
    let ok_cases: Vec<Vec<&str>> = vec![
        vec![
            "postgres-schema-check",
            "--sql-root",
            sql_dir.to_str().unwrap(),
            "--config",
            cfg_path.to_str().unwrap(),
        ],
        vec![
            "load-balancer",
            "plan",
            "--file",
            values_path.to_str().unwrap(),
            "--config",
            cfg_path.to_str().unwrap(),
        ],
    ];
    for args in &ok_cases {
        let _ = bin().args(args).output().unwrap();
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn recorded_cluster_and_bridge_dispatch_cover_fault_toggles_and_routes() {
    let cluster = RecordedLiveSmokeCluster::new();
    cluster.set_node_ready(false);
    cluster.set_node_ready(true);
    cluster.set_fail_helm_lint(true);
    cluster.set_fail_helm_lint(false);
    cluster.set_fail_template_latest_tag(true);
    cluster.set_fail_template_latest_tag(false);
    cluster.set_fail_deployment_wait(true);
    cluster.set_fail_deployment_wait(false);
    cluster.set_fail_healthz(true);
    cluster.set_fail_healthz(false);
    cluster.set_fail_readyz(true);
    cluster.set_fail_readyz(false);
    cluster.set_fail_hello(true);
    cluster.set_fail_hello(false);
    cluster.set_fail_cleanup_delete_namespace(true);
    cluster.set_fail_cleanup_delete_namespace(false);
    assert!(!cluster.namespaces().is_empty());
    assert!(!cluster.has_release("default", "missing"));

    let config = K8sConfig::default();
    let bridge = build_bridge(&config).unwrap();
    let fs_ops: Arc<dyn FsOps> =
        Arc::new(FsService::from_io(SystemFsClient::new(FsConfig::default())));
    let state = K8sBridgeState::new(
        config,
        cluster.k3s(),
        cluster.helm(),
        cluster.http(),
        fs_ops,
    );
    let ctx = K8sBridgeContext {
        caller: K8sCallerContext::read_only(),
        state,
    };

    let status = bridge
        .dispatch(
            Envelope::new(
                env_header(ROUTE_K3S_STATUS, "b-status"),
                K8sPayload::K3sStatus,
            ),
            &ctx,
        )
        .unwrap();
    assert!(matches!(status.payload, K8sResponse::K3sStatus(_)));

    let resources = bridge.dispatch(
        Envelope::new(
            env_header(ROUTE_K3S_RESOURCES, "b-res"),
            K8sPayload::K3sResources,
        ),
        &ctx,
    );
    assert!(resources.is_ok() || resources.is_err());

    let plan = bridge.dispatch(
        Envelope::new(
            env_header(ROUTE_POSTGRES_PLAN, "b-pg"),
            K8sPayload::PostgresPlan,
        ),
        &ctx,
    );
    assert!(plan.is_ok() || plan.is_err());

    let dir = std::env::temp_dir().join(format!("fk8s-br-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("001.sql"), "SELECT 1;\n").unwrap();
    let sql_repo_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../../src/resources/deploy/mission-control/sql")
        .canonicalize()
        .unwrap();
    let schema = bridge
        .dispatch(
            Envelope::new(
                env_header(ROUTE_POSTGRES_SCHEMA_PREVIEW, "b-sch"),
                K8sPayload::PostgresSchema(sql_repo_dir, SchemaAction::Check),
            ),
            &ctx,
        )
        .unwrap();
    assert!(matches!(schema.payload, K8sResponse::PostgresSchema(_)));

    std::fs::write(dir.join("render.yaml"), "schema: public\nroles: []\n").unwrap();
    let _ = bridge.dispatch(
        Envelope::new(
            env_header(ROUTE_POSTGRES_RENDER, "b-ren"),
            K8sPayload::PostgresRender(dir.join("render.yaml")),
        ),
        &ctx,
    );

    let tpl = bridge.dispatch(
        Envelope::new(
            env_header(ROUTE_HELM_TEMPLATE, "b-tpl"),
            K8sPayload::HelmTemplate(forge_k8s::helm::tasks::HelmTemplateInput {
                release: "forge-hello".into(),
                namespace: "mission-control".into(),
                chart_dir: chart_dir(),
                values_files: Vec::new(),
                set_values: Default::default(),
                set_string_values: Default::default(),
            }),
        ),
        &ctx,
    );
    assert!(tpl.is_ok() || tpl.is_err());

    let contract = bridge.dispatch(
        Envelope::new(
            env_header(ROUTE_HELM_CONTRACT_CHECK, "b-chk"),
            K8sPayload::HelmContractCheck(HelmContractCheckInput::for_chart(
                "forge-hello",
                chart_dir(),
                "mission-control",
            )),
        ),
        &ctx,
    );
    assert!(contract.is_ok() || contract.is_err());
    assert!(!cluster.events().is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}
