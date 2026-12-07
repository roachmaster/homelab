//! Offline integration coverage for `forge_ci::verifier` (`NativeHostEnv`, `SystemVerifierFs`,
//! `BootError`, `boot::ProcessFactory`, and binaries preserving `LLVM_PROFILE_FILE`).

use forge_ci::verifier::boot::{
    ProcessFactory, SystemVerifierFs, VerifierFsRequest, VerifierFsResponse,
};
use forge_ci::verifier::{HostEnv, NativeHostEnv};
use forge_core::io_client::IoClient;
use forge_core::provider::Factory;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT: AtomicU64 = AtomicU64::new(1);

fn temp_dir(prefix: &str) -> PathBuf {
    let seq = NEXT.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!("{prefix}-{}-{seq}", std::process::id()))
}

fn cleared_bin(bin: &str) -> Command {
    let mut cmd = Command::new(bin);
    cmd.stdin(Stdio::null()).env_clear();
    if let Ok(p) = std::env::var("LLVM_PROFILE_FILE") {
        cmd.env("LLVM_PROFILE_FILE", p);
    }
    cmd
}

#[test]
fn verifier_host_env_fs_factories_and_clis_fail_closed_offline() {
    let tmp = temp_dir("forge-verifier-test");
    std::fs::create_dir_all(&tmp).unwrap();

    let env = NativeHostEnv;
    assert_eq!(env.fs_root_uid(), 0);
    assert!(env.current_exe().is_ok());
    assert!(env.monotonic_ms().is_ok());
    let _ = env.resolve_opt_path(PathBuf::from("/opt/../etc/hosts").as_path());
    let _ = env.resolve_opt_path(PathBuf::from("/nonexistent/x").as_path());
    let _ = env.fixed_uid_lock_path();

    assert!(ProcessFactory.create().is_ok());

    let fs = SystemVerifierFs::new(tmp.clone());
    assert_eq!(fs.work_root(), tmp.as_path());
    let f = tmp.join("sub/test.txt");
    fs.execute(VerifierFsRequest::WriteBytes {
        path: f.clone(),
        bytes: b"abc".to_vec(),
    })
    .unwrap();
    assert_eq!(
        fs.execute(VerifierFsRequest::Exists(f.clone())).unwrap(),
        VerifierFsResponse::Exists(true)
    );
    assert_eq!(
        fs.execute(VerifierFsRequest::ReadBytes(f)).unwrap(),
        VerifierFsResponse::Bytes(b"abc".to_vec())
    );
    assert!(fs
        .execute(VerifierFsRequest::ReadBytes(tmp.join("missing")))
        .is_err());

    // Fail-closed CLI runs with LLVM_PROFILE_FILE preserved
    for bin in [
        env!("CARGO_BIN_EXE_forge-native-ci-check"),
        env!("CARGO_BIN_EXE_forge-ci-check"),
        env!("CARGO_BIN_EXE_forge-ci-build-child"),
    ] {
        let out = cleared_bin(bin).arg("invalid-arg").output().unwrap();
        assert!(!out.status.success());
    }

    let _ = std::fs::remove_dir_all(&tmp);
}
