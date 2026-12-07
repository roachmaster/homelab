//! Shared build and protected filesystem fixtures for release staging and smoke verification.
use forge_k8s::runtime_release::RuntimeRole;
use serde_json::json;
pub(super) const BINARY: &[u8] = b"\x7fELF fixture";
pub(super) const MAIN: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
pub(super) fn completed_job(role: RuntimeRole) -> Vec<u8> {
    let (package, binary) = match role {
        RuntimeRole::PgProxy => ("forge-postgres", "forge-pg-proxy"),
        RuntimeRole::Ci => ("forge-ci", "forge-ci-service"),
        RuntimeRole::EventRelay => ("forge-postgres", "forge-event-relay"),
        RuntimeRole::ProxyBootstrap => ("forge-k8s", "forge-proxy-bootstrap"),
        RuntimeRole::WorkspaceControl => ("forge-host", "forge-workspace-control"),
    };
    let mut args = vec![
        "build",
        "--manifest-path",
        "/source/src/rust/Cargo.toml",
        "--locked",
        "--offline",
        "--release",
        "-p",
        package,
        "--bin",
        binary,
    ];
    if role == RuntimeRole::EventRelay {
        args.extend(["--features", "jetstream"]);
    } else if role == RuntimeRole::WorkspaceControl {
        args.extend(["--no-default-features", "--features", "host"]);
    }
    let image = if role == RuntimeRole::Ci {
        super::planner::image()
    } else {
        format!("localhost/forge-base@sha256:{}", "b".repeat(64))
    };
    serde_json::to_vec(&json!({
        "metadata": {
            "uid": "build-fixture",
            "annotations": {"forge.thedevex.com/source-commit": MAIN},
        },
        "status": {"conditions": [{"type": "Complete", "status": "True"}]},
        "spec": {"template": {"spec": {
            "volumes": [
                {"name": "output", "hostPath": {"path": "/fixture/output"}},
                {"name": "source", "hostPath": {"type": "Directory"}},
            ],
            "containers": [{
                "command": ["/usr/local/cargo/bin/cargo"],
                "args": args,
                "image": image,
                "volumeMounts": [
                    {"name": "output", "mountPath": "/out"},
                    {"name": "source", "mountPath": "/source", "readOnly": true},
                ],
                "env": [{"name": "CARGO_TARGET_DIR", "value": "/out/target"}],
            }],
        }}},
    }))
    .unwrap()
}
