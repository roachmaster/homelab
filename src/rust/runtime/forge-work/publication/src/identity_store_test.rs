use super::*;
use serde_json::json;

fn owner() -> u32 {
    crate::publication::durable_files::effective_uid()
}

#[test]
fn persist_then_read_round_trips_and_replays() {
    let root = std::env::temp_dir().join(format!("forge-identity-store-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let path = root.join("scope").join("verification-identity.json");
    let value = json!({"version": "v", "n": 1});
    persist_identity_snapshot(&path, &value, owner()).unwrap();
    assert_eq!(read_identity_snapshot(&path, owner()).unwrap(), value);
    // Equal replay is admitted; a changed identity is not.
    persist_identity_snapshot(&path, &value, owner()).unwrap();
    let changed = json!({"version": "v", "n": 2});
    match persist_identity_snapshot(&path, &changed, owner()) {
        Err(IdentityStoreError::Invalid(message)) => {
            assert_eq!(
                message,
                "Existing verification generation cannot change identity"
            )
        }
        other => panic!("expected identity-change rejection, got {other:?}"),
    }
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn scope_rejects_relative_and_parent_paths() {
    assert!(scope(Path::new("relative.json"), 1024).is_err());
    assert!(scope(Path::new("/tmp/../etc.json"), 1024).is_err());
    assert!(scope(Path::new("/tmp/x.json"), 0).is_err());
}

#[test]
fn completed_write_releases_lock_while_duplicated_handle_is_alive() {
    let root = std::env::temp_dir().join(format!(
        "forge-identity-store-release-{}",
        uuid::Uuid::new_v4()
    ));
    std::fs::create_dir(&root).unwrap();
    let path = root.join("snapshot.lock");
    for result in [Ok(()), Err(IdentityStoreError::Invalid("unchanged".into()))] {
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(&path)
            .unwrap();
        lock.try_lock().unwrap();
        let duplicate = lock.try_clone().unwrap();
        let contender = OpenOptions::new()
            .read(true)
            .write(true)
            .open(&path)
            .unwrap();
        assert!(matches!(
            contender.try_lock(),
            Err(std::fs::TryLockError::WouldBlock)
        ));
        assert_eq!(finish_snapshot_write(&lock, result.clone()), result);
        drop(lock);
        contender.try_lock().unwrap();
        contender.unlock().unwrap();
        drop(duplicate);
    }
    std::fs::remove_dir_all(root).unwrap();
}
