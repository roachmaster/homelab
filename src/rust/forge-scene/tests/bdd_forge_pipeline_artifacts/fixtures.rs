//! Shared build and protected filesystem fixtures for release staging and smoke verification.
use forge_clients::fs::{FsError, FsRequest, FsResponse, MemoryFsClient};
use forge_core::io_client::IoClient;
use forge_k8s::runtime_release::RuntimeRole;
use serde_json::json;
use std::sync::{atomic::Ordering, Arc};
pub(super) const BINARY: &[u8] = b"\x7fELF fixture";
pub(super) const MAIN: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
/// Installed staging owns a provisioned root and can lose the durability reply
/// after a successful no-replace rename.
#[derive(Clone)]
pub(super) struct ReleaseFs(
    pub(super) MemoryFsClient,
    pub(super) RuntimeRole,
    pub(super) Arc<std::sync::atomic::AtomicBool>,
);
impl Default for ReleaseFs {
    fn default() -> Self {
        let fs = MemoryFsClient::new();
        fs.seed_protected_dir("/opt/homelab-forge/releases");
        Self(fs, RuntimeRole::default(), Default::default())
    }
}
impl IoClient for ReleaseFs {
    type Request = FsRequest;
    type Response = FsResponse;
    type Error = FsError;
    fn execute(&self, request: FsRequest) -> Result<FsResponse, FsError> {
        if self.2.load(Ordering::SeqCst) {
            if matches!(request, FsRequest::PublishDirectory { .. }) {
                self.0.execute(request)?;
                return Err(FsError::Io(
                    "simulated parent sync failure after rename".into(),
                ));
            }
            if matches!(request, FsRequest::ConfirmDirectoryPublication(_)) {
                return Err(FsError::Io("simulated confirmation sync failure".into()));
            }
        }
        self.0.execute(request)
    }
}

pub(super) fn completed_job(role: RuntimeRole) -> Vec<u8> {
    let (package, binary) = match role {
        RuntimeRole::PgProxy => ("forge-postgres", "forge-pg-proxy"),
        RuntimeRole::Ci => ("forge-ci-service", "forge-ci-service"),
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
