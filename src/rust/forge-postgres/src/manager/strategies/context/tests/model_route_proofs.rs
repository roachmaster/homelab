//! Validates protected proof manifests and their referenced artifacts.

use super::*;

#[test]
fn log_file_shape() {
    assert!(log_file_ok("cli-20261127_101530.log"));
    assert!(!log_file_ok("cli-2026112_101530.log"));
    assert!(!log_file_ok("cli-20261127_10153.log"));
    assert!(!log_file_ok("other-20261127_101530.log"));
    assert!(!log_file_ok("cli-20261127_101530.txt"));
}

#[test]
fn error_stamp_shape() {
    let line = "E1127 10:15:30.123456 9876 provider] quota_exceeded";
    let (month, day, time) = error_stamp(line).expect("stamp");
    assert_eq!((month, day), (11, 27));
    assert_eq!(time, "10:15:30.123456");
    assert!(error_stamp("I1127 10:15:30.123456 9876 provider] x").is_none());
    assert!(error_stamp("E1127 10:15:30.12345 9876 provider] x").is_none());
    assert!(error_stamp("E1127 10:15:30.123456 abc provider] x").is_none());
    assert!(error_stamp("E1127 10:15:30.123456 9876 ] x").is_none());
}

#[test]
fn ts_nanos_parses_postgres_rendering() {
    assert_eq!(ts_nanos("1970-01-01T00:00:00+00:00"), Some(0));
    assert_eq!(
        ts_nanos("2000-02-29T12:00:00.5+00:00"),
        Some(951_825_600_500_000_000)
    );
    assert_eq!(
        ts_nanos("2000-02-29T12:00:00Z"),
        Some(951_825_600_000_000_000)
    );
    assert_eq!(ts_nanos("2000-02-29 12:00:00"), None);
}

#[test]
fn read_private_enforces_owner_size_and_symlink_guards() {
    use std::os::unix::fs::{symlink, DirBuilderExt, MetadataExt, PermissionsExt};

    struct OwnedTempDir(std::path::PathBuf);

    impl OwnedTempDir {
        fn new() -> Self {
            let path =
                std::env::temp_dir().join(format!("forge-read-private-{}", uuid::Uuid::new_v4()));
            std::fs::DirBuilder::new()
                .mode(0o700)
                .create(&path)
                .expect("create private fixture");
            Self(path)
        }
    }

    impl Drop for OwnedTempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    let dir = OwnedTempDir::new();
    let file_path = dir.0.join("secret.txt");
    let payload: &[u8] = b"private-proof-bytes";
    std::fs::write(&file_path, payload).expect("write private file");
    std::fs::set_permissions(&file_path, std::fs::Permissions::from_mode(0o600))
        .expect("set private file permissions");

    let owner = MetadataExt::uid(&std::fs::metadata(&file_path).expect("file metadata"));
    let accepted = super::read_private(&file_path, payload.len(), Some(owner));
    assert_eq!(accepted.expect("read owned fixture"), payload);

    assert!(super::read_private(&file_path, payload.len() - 1, Some(owner)).is_err());
    assert!(super::read_private(&file_path, payload.len(), Some(owner.wrapping_add(1))).is_err());

    let symlink_path = dir.0.join("secret.link");
    symlink(&file_path, &symlink_path).expect("create symlink");
    assert!(super::read_private(&symlink_path, payload.len(), Some(owner)).is_err());
}
