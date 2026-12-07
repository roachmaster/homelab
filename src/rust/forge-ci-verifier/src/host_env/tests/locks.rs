use super::super::locks::{acquire_run_locks, owned_lock, LockWait};
use nix::unistd::geteuid;
use std::fs;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
#[test]
fn waiting_for_a_uid_lease_obeys_cancellation_and_deadline_without_releasing_owner() {
    let root = std::env::temp_dir().join(format!("verifier-lock-cancel-{}", uuid::Uuid::new_v4()));
    fs::create_dir(&root).unwrap();
    let path = root.join("uid.lock");
    let owner = geteuid().as_raw();
    let wait = LockWait {
        deadline: Instant::now() + Duration::from_secs(2),
        cancellation: Arc::new(AtomicBool::new(false)),
        cancel_file: None,
    };
    let held = owned_lock(&path, owner, &wait).unwrap();
    let cancelled = LockWait {
        deadline: Instant::now() + Duration::from_secs(2),
        cancellation: Arc::new(AtomicBool::new(true)),
        cancel_file: None,
    };
    assert!(owned_lock(&path, owner, &cancelled).is_err());
    let expired = LockWait {
        deadline: Instant::now() + Duration::from_millis(20),
        cancellation: Arc::new(AtomicBool::new(false)),
        cancel_file: None,
    };
    let before = Instant::now();
    assert!(owned_lock(&path, owner, &expired).is_err());
    assert!(before.elapsed() < Duration::from_secs(1));
    drop(held);
    assert!(owned_lock(&path, owner, &wait).is_ok());
    fs::remove_dir_all(root).unwrap();
}
#[test]
fn exact_and_native_scopes_cannot_hold_the_same_build_uid_simultaneously() {
    let root = std::env::temp_dir().join(format!("verifier-lock-{}", uuid::Uuid::new_v4()));
    fs::create_dir(&root).unwrap();
    let exact = root.join("exact-results");
    let native = root.join("native-results");
    fs::create_dir(&exact).unwrap();
    fs::create_dir(&native).unwrap();
    let global = root.join("build-uid.lock");
    let owner = geteuid().as_raw();
    let wait_for_lock = || LockWait {
        deadline: Instant::now() + Duration::from_secs(2),
        cancellation: Arc::new(AtomicBool::new(false)),
        cancel_file: None,
    };
    let (entered, entry) = std::sync::mpsc::channel();
    let (release, wait) = std::sync::mpsc::channel();
    let g = global.clone();
    let first = std::thread::spawn(move || {
        let _locks = acquire_run_locks(
            &g,
            &exact,
            "00000000-0000-0000-0000-000000000001",
            owner,
            &wait_for_lock(),
        )
        .unwrap();
        entered.send(()).unwrap();
        wait.recv_timeout(Duration::from_secs(2)).unwrap();
    });
    entry.recv_timeout(Duration::from_secs(2)).unwrap();
    let (attempt, attempted) = std::sync::mpsc::channel();
    let (entered, entry) = std::sync::mpsc::channel();
    let g = global.clone();
    let second = std::thread::spawn(move || {
        attempt.send(()).unwrap();
        let _locks = acquire_run_locks(
            &g,
            &native,
            "00000000-0000-0000-0000-000000000002",
            owner,
            &wait_for_lock(),
        )
        .unwrap();
        entered.send(()).unwrap();
    });
    attempted.recv_timeout(Duration::from_secs(2)).unwrap();
    assert!(entry.recv_timeout(Duration::from_millis(30)).is_err());
    release.send(()).unwrap();
    entry.recv_timeout(Duration::from_secs(2)).unwrap();
    first.join().unwrap();
    second.join().unwrap();
    fs::remove_dir_all(root).unwrap();
}
