use crate::fs::{FsConfig, FsError, FsRequest, FsResponse, MemoryFsClient, SystemFsClient};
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

#[test]
fn rooted_fs_clients_contain_paths_and_refuse_traversal_or_symlink_escapes() {
    let outbox = PathBuf::from("/Volumes/ForgeSSD/ide/bundles");
    let mem = MemoryFsClient::with_config(FsConfig::with_root(&outbox));

    // Relative paths resolve cleanly inside outbox.
    mem.execute(FsRequest::WriteBytes {
        path: PathBuf::from(".staging/homelab.part"),
        bytes: b"bundle".to_vec(),
    })
    .unwrap();
    mem.execute(FsRequest::Rename {
        from: PathBuf::from(".staging/homelab.part"),
        to: outbox.join("homelab-2ac697d8.bundle"),
    })
    .unwrap();
    assert_eq!(
        mem.execute(FsRequest::ReadBytes(PathBuf::from(
            "homelab-2ac697d8.bundle"
        )))
        .unwrap(),
        FsResponse::Bytes(b"bundle".to_vec())
    );

    // Temp dir with parent: None stays rooted inside outbox.
    let FsResponse::Path(tmp) = mem
        .execute(FsRequest::CreateTempDir {
            parent: None,
            prefix: "stage".into(),
        })
        .unwrap()
    else {
        panic!("expected FsResponse::Path");
    };
    assert!(tmp.starts_with(&outbox));

    // Parent traversal, outside absolute path, and FindExecutable fail closed.
    assert!(matches!(
        mem.execute(FsRequest::ReadBytes(PathBuf::from("../homelab/Cargo.toml"))),
        Err(FsError::Configuration(_))
    ));
    assert!(matches!(
        mem.execute(FsRequest::WriteBytes {
            path: PathBuf::from("/etc/passwd"),
            bytes: b"no".to_vec(),
        }),
        Err(FsError::Configuration(_))
    ));
    assert!(matches!(
        mem.execute(FsRequest::FindExecutable("git".into())),
        Err(FsError::Configuration(_))
    ));

    // Symlinked subdirectory traversal fails closed in both MemoryFsClient and SystemFsClient.
    mem.execute(FsRequest::SymlinkDir {
        target: outbox.join("real_sub"),
        link: outbox.join("link_sub"),
    })
    .unwrap();
    assert!(matches!(
        mem.execute(FsRequest::WriteBytes {
            path: outbox.join("link_sub/escaped.txt"),
            bytes: b"blocked".to_vec(),
        }),
        Err(FsError::Io(_))
    ));

    let scratch = temp_dir("forge-rooted-sys-fs");
    let _ = std::fs::remove_dir_all(&scratch);
    std::fs::create_dir_all(&scratch).unwrap();
    let sys = SystemFsClient::new(FsConfig::with_root(&scratch));
    sys.execute(FsRequest::WriteBytes {
        path: PathBuf::from("mappings.txt"),
        bytes: b"ok\n".to_vec(),
    })
    .unwrap();
    assert_eq!(
        sys.execute(FsRequest::ReadBytes(scratch.join("mappings.txt")))
            .unwrap(),
        FsResponse::Bytes(b"ok\n".to_vec())
    );
    assert!(matches!(
        sys.execute(FsRequest::ReadBytes(PathBuf::from("/etc/hosts"))),
        Err(FsError::Configuration(_))
    ));
    let _ = std::fs::remove_dir_all(&scratch);
}

#[test]
fn rooted_copy_tree_refuses_descendant_destination_symlinks_in_memory_and_system() {
    // 1. MemoryFsClient refuses CopyTreeFollowRoot when a descendant destination file or dir is symlinked.
    let mem_root = PathBuf::from("/virt/outbox");
    let mem = MemoryFsClient::with_config(FsConfig::with_root(&mem_root));
    mem.execute(FsRequest::WriteBytes {
        path: PathBuf::from("src/sub/file.txt"),
        bytes: b"new-bytes".to_vec(),
    })
    .unwrap();
    mem.execute(FsRequest::SymlinkDir {
        target: mem_root.join("outside_target.txt"),
        link: mem_root.join("dst/sub/file.txt"),
    })
    .unwrap();
    assert!(matches!(
        mem.execute(FsRequest::CopyTreeFollowRoot {
            from: PathBuf::from("src"),
            to: PathBuf::from("dst"),
            skip_names: vec![],
        }),
        Err(FsError::Io(_))
    ));

    // 2. SystemFsClient refuses descendant file and directory symlinks pointing outside fs.root.
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;

        let base = temp_dir("forge-rooted-copy-tree");
        let _ = std::fs::remove_dir_all(&base);
        let root = base.join("root");
        let outside = base.join("outside");
        std::fs::create_dir_all(root.join("src/nested")).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(root.join("src/nested/payload.txt"), b"overwrite-attempt").unwrap();

        let outside_file = outside.join("secret.txt");
        std::fs::write(&outside_file, b"protected").unwrap();

        // Case A: descendant destination file is a symlink pointing outside fs.root.
        std::fs::create_dir_all(root.join("dst_file/nested")).unwrap();
        symlink(&outside_file, root.join("dst_file/nested/payload.txt")).unwrap();

        let sys = SystemFsClient::new(FsConfig::with_root(&root));
        assert!(matches!(
            sys.execute(FsRequest::CopyTreeFollowRoot {
                from: PathBuf::from("src"),
                to: PathBuf::from("dst_file"),
                skip_names: vec![],
            }),
            Err(FsError::Io(_))
        ));
        assert_eq!(std::fs::read(&outside_file).unwrap(), b"protected");

        // Case B: descendant destination subdirectory is a symlink pointing outside fs.root.
        std::fs::create_dir_all(root.join("dst_dir")).unwrap();
        symlink(&outside, root.join("dst_dir/nested")).unwrap();
        assert!(matches!(
            sys.execute(FsRequest::CopyTreeFollowRoot {
                from: PathBuf::from("src"),
                to: PathBuf::from("dst_dir"),
                skip_names: vec![],
            }),
            Err(FsError::Io(_))
        ));
        assert!(!outside.join("payload.txt").exists());

        let _ = std::fs::remove_dir_all(&base);
    }
}
