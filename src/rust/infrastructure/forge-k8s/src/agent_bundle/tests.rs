//! Real filesystem fixtures exercise selection, atomic activation, and restart.
use super::*;
use forge_clients::{
    fs::{FsConfig, FsService, SystemFsClient},
    process::{boot::Config, ProcessService, SystemProcessClient},
};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    fs,
    os::unix::fs::{symlink, PermissionsExt},
    path::PathBuf,
    sync::Arc,
};

struct Fixture {
    root: PathBuf,
    global: PathBuf,
    local: PathBuf,
}
impl Fixture {
    fn new() -> Self {
        use forge_clients::fs::{FsOps, FsRequest, FsResponse};
        let fs = FsService::from_io(SystemFsClient::new(FsConfig::default()));
        let FsResponse::Path(root) = fs
            .execute(FsRequest::CreateTempDir {
                parent: None,
                prefix: "forge-proxy-bundle-".into(),
            })
            .unwrap()
        else {
            unreachable!()
        };
        let global = root.join("global");
        fs::create_dir(&global).unwrap();
        Self {
            local: root.join("agent"),
            global,
            root,
        }
    }
    fn install(&self, version: &str) {
        let path = self.global.join(version).join("codex");
        fs::create_dir_all(path.join("bin")).unwrap();
        let files=["forge-agent-proxy","forge-workspace-job","codex","codex-code-mode-host"].map(|name|{
            let body=format!("{name}-{version}");
            let p=path.join("bin").join(name);fs::write(&p,&body).unwrap();fs::set_permissions(&p,fs::Permissions::from_mode(0o555)).unwrap();
            json!({"path":format!("bin/{name}"),"sha256":format!("{:x}",Sha256::digest(body.as_bytes()))})
        });
        fs::write(
            path.join("manifest.json"),
            json!({"version":version,"agent":"codex","files":files}).to_string(),
        )
        .unwrap()
    }
    fn promote(&self, version: &str) {
        let next = self.global.join("next");
        symlink(version, &next).unwrap();
        fs::rename(next, self.global.join("latest")).unwrap()
    }
    fn bundle(&self) -> AgentBundle {
        AgentBundle::new(
            Arc::new(FsService::from_io(SystemFsClient::new(FsConfig::default()))),
            Arc::new(ProcessService::from_io(SystemProcessClient::new(
                Config::default(),
            ))),
            self.global.clone(),
            self.local.clone(),
            "codex",
        )
        .unwrap()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}
#[test]
fn interrupted_or_corrupt_release_never_replaces_the_active_pair() {
    let f = Fixture::new();
    let bundle = f.bundle();
    assert!(bundle.refresh().is_err());
    f.install("v1");
    f.promote("v1");
    let first = bundle.refresh().unwrap();
    f.install("v2");
    f.promote("v2");
    let proxy = f.global.join("v2/codex/bin/forge-agent-proxy");
    fs::remove_file(&proxy).unwrap();
    assert!(bundle.refresh().is_err());
    fs::write(proxy, b"corrupt").unwrap();
    assert!(bundle.refresh().is_err());
    assert_eq!(
        fs::canonicalize(f.local.join("active")).unwrap(),
        first.root
    );
    assert_eq!(
        fs::read_to_string(first.root.join("bin/codex")).unwrap(),
        "codex-v1"
    );
    assert_eq!(fs::read_dir(&f.local).unwrap().count(), 2);
}
#[test]
fn upgrade_leaves_the_old_process_tree_and_fallback_reverifies_retained_bytes() {
    let f = Fixture::new();
    f.install("v1");
    f.install("v2");
    f.promote("v1");
    let old = f.bundle().refresh().unwrap();
    f.promote("v2");
    let new = f.bundle().refresh().unwrap();
    assert_ne!(old.root, new.root);
    assert_eq!(
        fs::read_to_string(old.root.join("bin/codex-code-mode-host")).unwrap(),
        "codex-code-mode-host-v1"
    );
    f.promote("missing");
    let retained = f.bundle().refresh().unwrap();
    assert!(retained.degraded);
    assert_eq!(retained.root, new.root);
    fs::remove_file(new.root.join("bin/codex")).unwrap();
    assert!(f.bundle().refresh().is_err());
}

/// A publisher changes exactly one external input during a real filesystem copy.
#[test]
fn promotion_during_first_copy_keeps_both_executables_on_the_observed_version() {
    use forge_clients::fs::{FsError, FsRequest, FsResponse};
    use forge_core::io_client::IoClient;
    use std::sync::atomic::{AtomicBool, Ordering};
    struct PromotingFs {
        inner: SystemFsClient,
        global: PathBuf,
        promoted: Arc<AtomicBool>,
    }
    impl IoClient for PromotingFs {
        type Request = FsRequest;
        type Response = FsResponse;
        type Error = FsError;
        fn execute(&self, request: FsRequest) -> Result<FsResponse, FsError> {
            if matches!(&request, FsRequest::CopyFile { .. })
                && !self.promoted.swap(true, Ordering::SeqCst)
            {
                let next = self.global.join("next");
                symlink("v2", &next).unwrap();
                fs::rename(next, self.global.join("latest")).unwrap();
            }
            self.inner.execute(request)
        }
    }
    let f = Fixture::new();
    f.install("v1");
    f.install("v2");
    f.promote("v1");
    let promoted = Arc::new(AtomicBool::new(false));
    let bundle = AgentBundle::new(
        Arc::new(FsService::from_io(PromotingFs {
            inner: SystemFsClient::new(FsConfig::default()),
            global: f.global.clone(),
            promoted: promoted.clone(),
        })),
        Arc::new(ProcessService::from_io(SystemProcessClient::new(
            Config::default(),
        ))),
        f.global.clone(),
        f.local.clone(),
        "codex",
    )
    .unwrap();
    let running = bundle.refresh().unwrap();
    assert!(promoted.load(Ordering::SeqCst));
    assert_eq!(running.version, "v1");
    for name in ["codex", "forge-agent-proxy"] {
        assert_eq!(
            fs::read_to_string(running.root.join("bin").join(name)).unwrap(),
            format!("{name}-v1")
        );
    }
    assert_eq!(bundle.refresh().unwrap().version, "v2");
}

#[test]
fn writer_uses_the_verified_running_version_and_preserves_it_when_the_pvc_changes() {
    let f = Fixture::new();
    let private = f.root.join("pod");
    fs::create_dir(&private).unwrap();
    f.install("v1");
    f.promote("v1");
    let running = f.bundle().refresh().unwrap();
    f.install("v2");
    f.promote("v2");
    assert_eq!(f.bundle().stage_writer(&private).unwrap(), "v1");
    let binary = private.join("forge-workspace-job");
    assert_eq!(fs::read(&binary).unwrap(), b"forge-workspace-job-v1");
    let source = running.root.join("bin/forge-workspace-job");
    fs::remove_file(&source).unwrap();
    fs::copy(f.global.join("v2/codex/bin/forge-workspace-job"), &source).unwrap();
    assert!(f.bundle().stage_writer(&private).is_err());
    assert_eq!(fs::read(&binary).unwrap(), b"forge-workspace-job-v1");
    fs::remove_file(&source).unwrap();
    symlink(&binary, &source).unwrap();
    assert!(f.bundle().stage_writer(&private).is_err());
    fs::remove_file(f.global.join("v1/codex/manifest.json")).unwrap();
    assert!(f.bundle().stage_writer(&private).is_err());
    assert_eq!(fs::read(&binary).unwrap(), b"forge-workspace-job-v1");
}

#[test]
fn codex_staging_rejects_a_client_without_the_matched_companion() {
    assert_eq!(super::manifest::CODEX_PAIR_VERSION, "0.175.0");
    assert_eq!(super::manifest::CODEX_COMPANION, "bin/codex-code-mode-host");
    let digest = "a".repeat(64);
    let entry = |path: &str| json!({"path": path, "sha256": digest});
    let client_only = json!({
        "version": "0.175.0",
        "agent": "codex",
        "files": [
            entry("bin/forge-agent-proxy"),
            entry("bin/forge-workspace-job"),
            entry("bin/codex"),
        ]
    });
    assert!(
        super::manifest::Manifest::parse(client_only.to_string().as_bytes(), "codex").is_err(),
        "a client-only codex bundle must fail staging"
    );
    let paired = json!({
        "version": "0.175.0",
        "agent": "codex",
        "files": [
            entry("bin/forge-agent-proxy"),
            entry("bin/forge-workspace-job"),
            entry("bin/codex"),
            entry("bin/codex-code-mode-host"),
        ]
    });
    assert!(super::manifest::Manifest::parse(paired.to_string().as_bytes(), "codex").is_ok());
    let agy = json!({
        "version": "v1",
        "agent": "agy",
        "files": [
            entry("bin/forge-agent-proxy"),
            entry("bin/forge-workspace-job"),
            entry("bin/agy"),
        ]
    });
    assert!(super::manifest::Manifest::parse(agy.to_string().as_bytes(), "agy").is_ok());

    let f = Fixture::new();
    f.install("v1");
    fs::remove_file(f.global.join("v1/codex/bin/codex-code-mode-host")).unwrap();
    f.promote("v1");
    assert!(f.bundle().refresh().is_err());
}
