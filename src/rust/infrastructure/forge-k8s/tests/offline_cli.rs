use forge_clients::fs::{FsConfig, FsOps, FsRequest, FsResponse, FsService, SystemFsClient};
use forge_clients::process::{
    EnvPolicy, ExitStatus, ProcessRequest, ProcessResponse, StdinPolicy, StdioPolicy,
    SystemProcessClient, TeardownPolicy, TimeoutPolicy,
};
use forge_core::io_client::IoClient;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::time::Duration;

fn repo_root() -> &'static Path {
    Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../../.."))
}

fn run(args: &[&str]) -> ProcessResponse {
    let mut argv = vec![env!("CARGO_BIN_EXE_forge-k8s").into()];
    argv.extend(args.iter().map(|arg| (*arg).into()));
    let response = SystemProcessClient::default()
        .execute(ProcessRequest {
            argv,
            cwd: Some(repo_root().into()),
            env: EnvPolicy::Cleared {
                retain: vec!["LLVM_PROFILE_FILE".into()],
                set: Default::default(),
            },
            stdin: StdinPolicy::Null,
            stdio: StdioPolicy::Capture {
                max_stdout: Some(8 * 1024 * 1024),
                max_stderr: Some(64 * 1024),
                discard_stderr: false,
            },
            timeout: TimeoutPolicy::Bounded(Duration::from_secs(15)),
            teardown: TeardownPolicy::KillChild,
            credentials: None,
        })
        .expect("launch the built Forge binary");
    assert!(response.cleanup_confirmed);
    assert!(!response.timed_out && !response.stdout_truncated && !response.stderr_truncated);
    response
}

fn success(args: &[&str]) -> String {
    let output = run(args);
    assert!(
        output.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.stderr.is_empty());
    String::from_utf8(output.stdout).unwrap()
}

fn rejected(args: &[&str], message: &str) {
    let output = run(args);
    assert_eq!(output.status, ExitStatus::Exited(1), "{args:?}");
    assert!(output.stdout.is_empty(), "{args:?}");
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(stderr.starts_with("forge-k8s: "), "{stderr}");
    assert!(stderr.contains(message), "{stderr}");
}

struct OwnedFiles {
    path: PathBuf,
    fs: FsService,
}

impl OwnedFiles {
    fn new() -> Self {
        let fs = FsService::from_io(SystemFsClient::new(FsConfig::default()));
        let FsResponse::Path(path) = fs
            .execute(FsRequest::CreateTempDir {
                parent: None,
                prefix: "forge-k8s-cli".into(),
            })
            .unwrap()
        else {
            panic!("expected a fixture directory");
        };
        Self { path, fs }
    }

    fn write(&self, name: &str, contents: &str) -> PathBuf {
        let path = self.path.join(name);
        self.fs
            .write_bytes(path.clone(), contents.as_bytes().to_vec())
            .unwrap();
        path
    }
}

impl Drop for OwnedFiles {
    fn drop(&mut self) {
        let _ = self.fs.execute(FsRequest::RemoveDirAll(self.path.clone()));
    }
}

#[test]
fn cli_catalog_and_preflight_reject_unapproved_operations() {
    let catalog: Value = serde_json::from_str(&success(&["describe"])).unwrap();
    let rows = catalog.as_array().unwrap();
    assert!(rows.len() >= 12);
    assert!(rows.iter().any(|row| {
        row["name"] == "k3s.install"
            && row["arg_count"].as_u64().unwrap() >= 3
            && !row["help"].as_str().unwrap().is_empty()
    }));
    assert!(success(&["--help"]).contains("forge-k8s postgres-schema-render"));
    rejected(&[], "Usage:");
    rejected(&["install"], "requires --i-understand-host-install");
    rejected(&["live-smoke"], "missing --namespace");
    rejected(&["base-image", "build"], "missing --file");
    rejected(&["postgres-schema-apply"], "missing --pod");
    rejected(&["runtime-release-stage"], "missing --config");
    rejected(&["host-service", "unowned", "disable"], "usage:");
}

#[test]
fn cli_validates_explicit_deployment_yaml() {
    let files = OwnedFiles::new();
    let config = files.write(
        "config.yaml",
        "k3s:\n  node_name: branch-fixture\nhelm:\n  chart_root: src/resources/deploy/k8s/charts\n",
    );
    assert_eq!(
        success(&["validate-config", config.to_str().unwrap()]).trim(),
        "valid config: node=branch-fixture chart_root=src/resources/deploy/k8s/charts"
    );
    let invalid = files.write("invalid.yaml", "k3s: {}\nhelm:\n  chart_root: ../charts\n");
    rejected(
        &["validate-config", invalid.to_str().unwrap()],
        "helm.chart_root",
    );
}

#[test]
fn cli_plans_the_base_image_without_provisioning() {
    let output: Value = serde_json::from_str(&success(&[
        "base-image",
        "plan",
        "--file",
        "src/resources/deploy/k8s/environments/mission-control/forge-base.yaml",
    ]))
    .unwrap();
    let plan = &output["BaseImage"];
    assert!(plan["image"]
        .as_str()
        .unwrap()
        .starts_with("localhost/forge-base:"));
    let containerfile = plan["containerfile"].as_str().unwrap();
    assert!(containerfile.contains("FROM docker.io/library/rust:1.97.1-bookworm"));
    assert!(containerfile.contains("WORKDIR /workspace"));
    assert_eq!(plan["archive"], Value::Null);
}

#[test]
fn cli_renders_schema_and_rejects_an_invalid_primary_key() {
    let files = OwnedFiles::new();
    let schema = files.write(
        "schema.yaml",
        "database: fixture_db\ntables:\n  - schema: app\n    name: notes\n    columns:\n      - {name: id, type: bigint, identity: true}\n    primary_key: [id]\n",
    );
    let sql = success(&["postgres-render", "--file", schema.to_str().unwrap()]);
    assert_eq!(
        sql,
        "CREATE TABLE \"app\".\"notes\" (\n  \"id\" bigint GENERATED BY DEFAULT AS IDENTITY,\n  PRIMARY KEY (\"id\")\n);\n"
    );
    let invalid = files.write(
        "invalid.yaml",
        "tables:\n  - name: notes\n    columns:\n      - {name: id, type: integer}\n    primary_key: [missing]\n",
    );
    rejected(
        &["postgres-render", "--file", invalid.to_str().unwrap()],
        "missing",
    );
}

#[test]
fn cli_renders_declared_postgres_phases_without_applying_them() {
    let report: Value = serde_json::from_str(&success(&["postgres-schema-check"])).unwrap();
    assert_eq!(report["postgres_major"], 16);
    assert!(report["migrations"].as_u64().unwrap() >= 54);
    assert_eq!(report["held_migrations"][0], "0055_pg_proxy_cutover.sql");
    assert!(report["sql"].is_null());
    let sql = success(&["postgres-schema-render", "--phase", "verify-behavior"]);
    assert!(sql.contains("WHERE version = 55"));
    assert!(sql.contains("SET ROLE forge_agent;"));
    assert!(sql.contains("ROLLBACK;"));
    rejected(
        &["postgres-schema-render", "--phase", "undeclared"],
        "unknown schema phase",
    );
}
