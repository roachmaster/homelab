use super::super::{
    capture_intent, cleanup_recorded_temporary_in, preserve_abandoned, record_temporary,
    DeadlineGuard,
};
use crate::verifier::filesystem::write_new;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::time::{Duration, Instant};
#[test]
fn deadline_cancels_without_polling_and_drop_joins_promptly() {
    let flag = Arc::new(AtomicBool::new(false));
    let guard = DeadlineGuard::start(
        Instant::now() + Duration::from_millis(10),
        flag.clone(),
        None,
    )
    .unwrap();
    std::thread::sleep(Duration::from_millis(25));
    assert!(flag.load(Ordering::SeqCst));
    drop(guard);
    let flag = Arc::new(AtomicBool::new(false));
    let start = Instant::now();
    drop(
        DeadlineGuard::start(
            Instant::now() + Duration::from_secs(3600),
            flag.clone(),
            None,
        )
        .unwrap(),
    );
    assert!(start.elapsed() < Duration::from_secs(1));
    assert!(!flag.load(Ordering::SeqCst));
}
#[test]
fn abandoned_retries_preserve_bytes_and_frozen_intent() {
    let root = std::env::temp_dir().join(format!("native-abandoned-{}", uuid::Uuid::new_v4()));
    fs::create_dir(&root).unwrap();
    fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
    let uid = nix::unistd::geteuid().as_raw();
    let gid = nix::unistd::getegid().as_raw();
    let action = uuid::Uuid::new_v4().to_string();
    capture_intent(&root, &action, b"original intent\n", uid, gid).unwrap();
    assert_eq!(
        capture_intent(&root, &action, b"different", uid, gid).unwrap_err(),
        "replay_intent_changed"
    );
    write_new(
        &root.join(format!("{action}.log")),
        b"real partial output\n",
        uid,
        gid,
        0o640,
    )
    .unwrap();
    preserve_abandoned(&root, &action, uid).unwrap();
    assert!(!root.join(format!("{action}.log")).exists());
    let saved = fs::read_dir(&root)
        .unwrap()
        .flatten()
        .find(|i| i.file_name().to_str().unwrap().contains("abandoned-"))
        .unwrap();
    assert_eq!(fs::read(saved.path()).unwrap(), b"real partial output\n");
    assert_eq!(
        fs::read(root.join(format!("{action}.captured-request.json"))).unwrap(),
        b"original intent\n"
    );
    fs::remove_dir_all(root).unwrap();
}
#[test]
fn retry_cleans_only_exact_recorded_temporary_and_rejects_symlink_or_unrelated_path() {
    let active = std::env::temp_dir().join(format!("native-active-{}", uuid::Uuid::new_v4()));
    fs::create_dir(&active).unwrap();
    fs::set_permissions(&active, fs::Permissions::from_mode(0o700)).unwrap();
    let uid = nix::unistd::geteuid().as_raw();
    let gid = nix::unistd::getegid().as_raw();
    #[cfg(target_os = "linux")]
    let tmp_root = std::path::PathBuf::from("/tmp");
    #[cfg(not(target_os = "linux"))]
    let tmp_root = fs::canonicalize("/tmp").unwrap();
    let temporary = tmp_root.join(format!("fci-{}", uuid::Uuid::new_v4().simple()));
    record_temporary(&active, &temporary, uid, uid, gid).unwrap();
    cleanup_recorded_temporary_in(&active, uid, uid, &tmp_root).unwrap();
    fs::create_dir(&temporary).unwrap();
    fs::set_permissions(&temporary, fs::Permissions::from_mode(0o700)).unwrap();
    fs::write(temporary.join("scratch"), b"actual partial scratch").unwrap();
    cleanup_recorded_temporary_in(&active, uid, uid, &tmp_root).unwrap();
    assert!(!temporary.exists());
    std::os::unix::fs::symlink(&active, &temporary).unwrap();
    assert_eq!(
        cleanup_recorded_temporary_in(&active, uid, uid, &tmp_root).unwrap_err(),
        "unsafe_recorded_temporary"
    );
    assert!(active.exists());
    fs::remove_file(&temporary).unwrap();
    let raw =
        serde_json::to_vec(&serde_json::json!({"version":1,"path":active,"uid":uid})).unwrap();
    fs::write(active.join("temporary.json"), raw).unwrap();
    assert_eq!(
        cleanup_recorded_temporary_in(&active, uid, uid, &tmp_root).unwrap_err(),
        "invalid_temporary_record"
    );
    assert!(active.exists());
    fs::remove_dir_all(active).unwrap();
}
