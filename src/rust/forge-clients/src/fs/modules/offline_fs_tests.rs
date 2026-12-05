use super::memory::MemoryFsClient;
use super::system::SystemFsClient;
use super::types::{FsConfig, FsRequest, FsResponse};
use forge_core::io_client::IoClient;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT: AtomicU64 = AtomicU64::new(1);

fn temp_dir(prefix: &str) -> PathBuf {
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!("{prefix}-{}-{id}", std::process::id()))
}

#[test]
fn offline_fs_clients_cover_memory_and_system_branches() {
    assert!(FsConfig::with_root("relative/path").validate().is_err());
    assert!(FsConfig::with_root("/abs/../escape").validate().is_err());
    assert!(FsConfig::with_root("/abs/ok").validate().is_ok());

    let mem = MemoryFsClient::default();
    let root = PathBuf::from("/virt/root");
    mem.seed_dir(&root);
    mem.seed_protected_dir(root.join("prot"));
    mem.seed_root_owned_file(root.join("prot/r.txt"), b"ok".to_vec());
    mem.seed_root_owned_executable(root.join("prot/bin"), b"elf".to_vec());
    mem.seed_executable("echo", "/usr/bin/echo");

    mem.execute(FsRequest::WriteBytes {
        path: root.join("sub/a.txt"),
        bytes: b"one".to_vec(),
    })
    .unwrap();
    mem.execute(FsRequest::AppendBytes {
        path: root.join("sub/a.txt"),
        bytes: b"-two".to_vec(),
    })
    .unwrap();
    assert_eq!(
        mem.execute(FsRequest::ReadBytes(root.join("sub/a.txt")))
            .unwrap(),
        FsResponse::Bytes(b"one-two".to_vec())
    );
    mem.execute(FsRequest::CopyFile {
        from: root.join("sub/a.txt"),
        to: root.join("sub/b.txt"),
    })
    .unwrap();
    mem.execute(FsRequest::Rename {
        from: root.join("sub/b.txt"),
        to: root.join("sub/c.txt"),
    })
    .unwrap();
    assert_eq!(
        mem.execute(FsRequest::ReadRootOwnedFile {
            path: root.join("prot/r.txt"),
            max_bytes: 16,
        })
        .unwrap(),
        FsResponse::Bytes(b"ok".to_vec())
    );
    assert_eq!(
        mem.execute(FsRequest::ReadConfirmedProtectedReport {
            path: root.join("prot/r.txt"),
            max_bytes: 16,
        })
        .unwrap(),
        FsResponse::Bytes(b"ok".to_vec())
    );
    assert_eq!(
        mem.execute(FsRequest::ReadRootOwnedExecutable {
            path: root.join("prot/bin"),
            max_bytes: 16,
        })
        .unwrap(),
        FsResponse::Bytes(b"elf".to_vec())
    );
    let _ = mem.execute(FsRequest::CreateProtectedStaging {
        parent: root.join("prot"),
    });
    let _ = mem.execute(FsRequest::PublishProtectedReport {
        path: root.join("prot/new_report.txt"),
        bytes: b"done".to_vec(),
        max_bytes: 64,
    });
    mem.execute(FsRequest::ReplacePrivateTransfer {
        path: root.join("priv.bin"),
        bytes: b"1234".to_vec(),
    })
    .unwrap();
    assert_eq!(
        mem.execute(FsRequest::ReadPrivateTransfer {
            path: root.join("priv.bin"),
            expected_bytes: 4,
        })
        .unwrap(),
        FsResponse::Bytes(b"1234".to_vec())
    );
    mem.execute(FsRequest::ConfirmDirectoryPublication(root.clone()))
        .unwrap();
    assert_eq!(
        mem.execute(FsRequest::FindExecutable("echo".into()))
            .unwrap(),
        FsResponse::OptPath(Some(PathBuf::from("/usr/bin/echo")))
    );
    assert!(!mem.recorded_requests().is_empty());

    // SystemFsClient offline in a scratch dir
    let dir = temp_dir("forge-sys-fs");
    let _ = std::fs::remove_dir_all(&dir);
    let sys = SystemFsClient::new(FsConfig::default());
    assert!(sys.config().root.is_none());
    sys.execute(FsRequest::CreateDirAll(dir.join("a/b")))
        .unwrap();
    sys.execute(FsRequest::WriteBytes {
        path: dir.join("a/b/f.txt"),
        bytes: b"hi".to_vec(),
    })
    .unwrap();
    sys.execute(FsRequest::AppendBytes {
        path: dir.join("a/b/f.txt"),
        bytes: b"!".to_vec(),
    })
    .unwrap();
    assert_eq!(
        sys.execute(FsRequest::IsFile(dir.join("a/b/f.txt")))
            .unwrap(),
        FsResponse::Bool(true)
    );
    assert_eq!(
        sys.execute(FsRequest::FileLen(dir.join("a/b/f.txt")))
            .unwrap(),
        FsResponse::Len(3)
    );
    sys.execute(FsRequest::CopyFile {
        from: dir.join("a/b/f.txt"),
        to: dir.join("a/b/g.txt"),
    })
    .unwrap();
    sys.execute(FsRequest::Rename {
        from: dir.join("a/b/g.txt"),
        to: dir.join("a/b/h.txt"),
    })
    .unwrap();
    let _ = sys.execute(FsRequest::ListDir(dir.join("a/b"))).unwrap();
    let _ = sys
        .execute(FsRequest::WalkFiles {
            root: dir.clone(),
            skip_dirs: vec![],
        })
        .unwrap();
    let stage = match sys
        .execute(FsRequest::CreateTempDir {
            parent: Some(dir.clone()),
            prefix: "tmp-".into(),
        })
        .unwrap()
    {
        FsResponse::Path(p) => p,
        other => panic!("{other:?}"),
    };
    sys.execute(FsRequest::CopyTreeFollowRoot {
        from: dir.join("a"),
        to: stage.join("copied"),
        skip_names: vec![],
    })
    .unwrap();
    let _ = sys.execute(FsRequest::ConfirmDirectoryPublication(stage.join("copied")));
    sys.execute(FsRequest::RemoveFile(dir.join("a/b/h.txt")))
        .unwrap();
    let _ = sys
        .execute(FsRequest::Exists(dir.join("a/b/h.txt")))
        .unwrap();
    let _ = sys
        .execute(FsRequest::IsSymlink(dir.join("a/b/f.txt")))
        .unwrap();
    let _ = sys.execute(FsRequest::RemoveDirAll(dir)).unwrap();
}
