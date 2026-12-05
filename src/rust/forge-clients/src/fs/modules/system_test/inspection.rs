//! Directory traversal, executable selection and protected reads.

use super::*;

#[test]
fn scoped_directory_observes_links_listings_and_walks() {
    let fs = ScopedFs::open("observe");
    let root = fs.fresh_dir("mount");
    let other = fs.fresh_dir("mount");
    assert_ne!(root, other);
    let client = &fs.client;
    let file = root.join("data.txt");
    let inner = root.join("sub/inner.txt");
    let only = root.join("empty/only.txt");
    let hidden = root.join("skip-dir/hidden.txt");
    let keep = root.join("keep.txt");
    write_file(client, file.clone(), b"data");
    write_file(client, inner.clone(), b"inner");
    write_file(client, only.clone(), b"only");
    write_file(client, hidden.clone(), b"hide");
    write_file(client, keep.clone(), b"keep");
    let file_link = root.join("data-link");
    let dir_link = root.join("sub-link");
    let dangling = root.join("dangling");
    let absent = root.join("absent-target");
    let alias = root.join("sub/alias");
    assert_unit(
        client,
        FsRequest::SymlinkDir {
            target: file.clone(),
            link: file_link.clone(),
        },
    );
    assert_unit(
        client,
        FsRequest::SymlinkDir {
            target: root.join("sub"),
            link: dir_link.clone(),
        },
    );
    assert_unit(
        client,
        FsRequest::SymlinkDir {
            target: absent.clone(),
            link: dangling.clone(),
        },
    );
    assert_unit(
        client,
        FsRequest::SymlinkDir {
            target: root.join("empty"),
            link: alias.clone(),
        },
    );

    let observations = [
        (FsRequest::IsSymlink(file.clone()), false),
        (FsRequest::IsSymlink(file_link.clone()), true),
        (FsRequest::IsSymlink(dir_link.clone()), true),
        (FsRequest::IsSymlink(dangling.clone()), true),
        (FsRequest::IsSymlink(root.join("missing")), false),
        (FsRequest::IsFile(file.clone()), true),
        (FsRequest::IsFile(file_link.clone()), true),
        (FsRequest::IsFile(dir_link.clone()), false),
        (FsRequest::IsFile(dangling.clone()), false),
        (FsRequest::IsFile(root.join("sub")), false),
        (FsRequest::IsDir(root.join("sub")), true),
        (FsRequest::IsDir(dir_link.clone()), true),
        (FsRequest::IsDir(file.clone()), false),
        (FsRequest::IsDir(file_link.clone()), false),
        (FsRequest::IsDir(dangling.clone()), false),
        (FsRequest::Exists(file.clone()), true),
        (FsRequest::Exists(file_link.clone()), true),
        (FsRequest::Exists(dir_link.clone()), true),
        (FsRequest::Exists(dangling.clone()), false),
        (FsRequest::Exists(root.join("missing")), false),
    ];
    for (request, expected) in observations {
        assert_bool(client, request, expected);
    }
    assert_eq!(
        client
            .execute(FsRequest::ReadLink(file_link.clone()))
            .unwrap(),
        FsResponse::Path(file.clone())
    );
    assert_eq!(
        client
            .execute(FsRequest::ReadLink(dangling.clone()))
            .unwrap(),
        FsResponse::Path(absent.clone())
    );
    assert_eq!(
        client.execute(FsRequest::ListDir(root.clone())).unwrap(),
        FsResponse::Entries(vec![
            "dangling".into(),
            "data-link".into(),
            "data.txt".into(),
            "empty".into(),
            "keep.txt".into(),
            "skip-dir".into(),
            "sub".into(),
            "sub-link".into(),
        ])
    );
    assert_eq!(
        client
            .execute(FsRequest::ListDir(dir_link.clone()))
            .unwrap(),
        FsResponse::Entries(vec!["alias".into(), "inner.txt".into()])
    );
    assert_eq!(
        client
            .execute(FsRequest::FileLen(file_link.clone()))
            .unwrap(),
        FsResponse::Len(4)
    );

    let link_read_err = fs::read_link(&file).unwrap_err();
    assert_io(
        client,
        FsRequest::ReadLink(file.clone()),
        format!("read_link {}: {link_read_err}", file.display()),
    );
    let missing = root.join("missing");
    let missing_link_err = fs::read_link(&missing).unwrap_err();
    assert_io(
        client,
        FsRequest::ReadLink(missing.clone()),
        format!("read_link {}: {missing_link_err}", missing.display()),
    );
    let dangling_len_err = fs::metadata(&dangling).unwrap_err();
    assert_io(
        client,
        FsRequest::FileLen(dangling.clone()),
        format!("metadata {}: {dangling_len_err}", dangling.display()),
    );
    let list_file_err = fs::read_dir(&file).unwrap_err();
    assert_io(
        client,
        FsRequest::ListDir(file.clone()),
        format!("read_dir {}: {list_file_err}", file.display()),
    );

    assert_unit(
        client,
        FsRequest::AppendBytes {
            path: file_link.clone(),
            bytes: b"!".to_vec(),
        },
    );
    assert_bytes(client, &file, b"data!");
    write_file(client, file_link.clone(), b"DATA");
    assert_bytes(client, &file, b"DATA");
    assert_eq!(
        client
            .execute(FsRequest::ReadLink(file_link.clone()))
            .unwrap(),
        FsResponse::Path(file.clone())
    );

    let copied = root.join("copied-from-link.txt");
    assert_unit(
        client,
        FsRequest::CopyFile {
            from: file_link.clone(),
            to: copied.clone(),
        },
    );
    assert_bool(client, FsRequest::IsSymlink(copied.clone()), false);
    assert_bytes(client, &copied, b"DATA");
    assert_bool(client, FsRequest::IsSymlink(file_link.clone()), true);

    let moved = root.join("data-link-moved");
    assert_unit(
        client,
        FsRequest::Rename {
            from: file_link.clone(),
            to: moved.clone(),
        },
    );
    assert_bool(client, FsRequest::Exists(file_link), false);
    assert_bool(client, FsRequest::IsSymlink(moved.clone()), true);
    assert_eq!(
        client.execute(FsRequest::ReadLink(moved.clone())).unwrap(),
        FsResponse::Path(file.clone())
    );
    assert_unit(client, FsRequest::RemoveFile(moved));
    assert_bytes(client, &file, b"DATA");

    let symlink_err = symlink(root.join("sub"), &file).unwrap_err();
    assert_io(
        client,
        FsRequest::SymlinkDir {
            target: root.join("sub"),
            link: file.clone(),
        },
        format!(
            "symlink_dir {} -> {}: {symlink_err}",
            root.join("sub").display(),
            file.display()
        ),
    );
    assert_bytes(client, &file, b"DATA");
    assert_bool(client, FsRequest::IsSymlink(file.clone()), false);

    assert_eq!(
        client
            .execute(FsRequest::WalkFiles {
                root: root.clone(),
                skip_dirs: vec!["skip-dir".into()],
            })
            .unwrap(),
        FsResponse::Paths(vec![
            copied,
            file.clone(),
            only.clone(),
            keep,
            inner.clone(),
        ])
    );
    assert_bytes(client, &hidden, b"hide");
    assert_eq!(
        client
            .execute(FsRequest::WalkFiles {
                root: root.join("sub"),
                skip_dirs: Vec::new(),
            })
            .unwrap(),
        FsResponse::Paths(vec![inner.clone()])
    );
    assert_eq!(
        client
            .execute(FsRequest::WalkFiles {
                root: dir_link,
                skip_dirs: Vec::new(),
            })
            .unwrap(),
        FsResponse::Paths(vec![root.join("sub-link/inner.txt")])
    );
    assert_eq!(
        client
            .execute(FsRequest::WalkFiles {
                root: file.clone(),
                skip_dirs: Vec::new(),
            })
            .unwrap(),
        FsResponse::Paths(Vec::new())
    );
    assert_eq!(
        client
            .execute(FsRequest::WalkFiles {
                root: missing,
                skip_dirs: Vec::new(),
            })
            .unwrap(),
        FsResponse::Paths(Vec::new())
    );
    assert_eq!(
        client
            .execute(FsRequest::WalkFiles {
                root: dangling,
                skip_dirs: Vec::new(),
            })
            .unwrap(),
        FsResponse::Paths(Vec::new())
    );
    assert_eq!(
        client
            .execute(FsRequest::WalkFiles {
                root: root.join("empty"),
                skip_dirs: Vec::new(),
            })
            .unwrap(),
        FsResponse::Paths(vec![only])
    );
}

#[test]
fn find_executable_uses_explicit_paths_without_editing_path() {
    let path_before = std::env::var_os("PATH");
    let fs = ScopedFs::open("exec");
    let root = fs.fresh_dir("bin");
    let client = &fs.client;
    let tool = root.join("bin/tool");
    let plain = root.join("bin/plain");
    let folder = root.join("bin/folder");
    write_file(client, tool.clone(), b"#!/bin/sh\n");
    write_file(client, plain.clone(), b"text");
    fs::set_permissions(&tool, fs::Permissions::from_mode(0o755)).unwrap();
    fs::set_permissions(&plain, fs::Permissions::from_mode(0o644)).unwrap();
    assert_unit(client, FsRequest::CreateDirAll(folder.clone()));

    assert_eq!(
        client
            .execute(FsRequest::FindExecutable(String::new()))
            .unwrap(),
        FsResponse::OptPath(None)
    );
    assert_eq!(
        client
            .execute(FsRequest::FindExecutable(" \t".into()))
            .unwrap(),
        FsResponse::OptPath(None)
    );
    assert_eq!(
        client
            .execute(FsRequest::FindExecutable(tool.display().to_string()))
            .unwrap(),
        FsResponse::OptPath(Some(tool.clone()))
    );
    let via_parent = root.join("bin/../bin/tool");
    assert_eq!(
        client
            .execute(FsRequest::FindExecutable(via_parent.display().to_string()))
            .unwrap(),
        FsResponse::OptPath(Some(via_parent))
    );
    assert_eq!(
        client
            .execute(FsRequest::FindExecutable(plain.display().to_string()))
            .unwrap(),
        FsResponse::OptPath(None)
    );
    assert_eq!(
        client
            .execute(FsRequest::FindExecutable(folder.display().to_string()))
            .unwrap(),
        FsResponse::OptPath(None)
    );
    assert_eq!(
        client
            .execute(FsRequest::FindExecutable(
                root.join("bin/missing").display().to_string()
            ))
            .unwrap(),
        FsResponse::OptPath(None)
    );
    let relative = PathBuf::from(format!("{}/tool", unique_label("rel")));
    assert!(relative.components().count() > 1);
    assert_eq!(
        client
            .execute(FsRequest::FindExecutable(relative.display().to_string()))
            .unwrap(),
        FsResponse::OptPath(None)
    );

    let expected_sh = std::env::var_os("PATH").and_then(|paths| {
        std::env::split_paths(&paths)
            .map(|dir| dir.join("sh"))
            .find(|candidate| {
                candidate.is_file()
                    && fs::metadata(candidate)
                        .map(|meta| meta.permissions().mode() & 0o111 != 0)
                        .unwrap_or(false)
            })
    });
    assert_eq!(
        client
            .execute(FsRequest::FindExecutable("sh".into()))
            .unwrap(),
        FsResponse::OptPath(expected_sh.clone())
    );
    assert!(expected_sh.is_some());
    assert_eq!(
        client
            .execute(FsRequest::FindExecutable(
                "forge-clients-no-such-executable".into()
            ))
            .unwrap(),
        FsResponse::OptPath(None)
    );
    assert_eq!(std::env::var_os("PATH"), path_before);
}

#[test]
fn read_root_owned_file_rejects_unprotected_paths() {
    let fs = ScopedFs::open("protected");
    let root = fs.fresh_dir("root");
    let client = &fs.client;
    let file = root.join("note.txt");
    write_file(client, file.clone(), b"note");
    let unsafe_file = FsError::Io("expected a protected root-owned file".into());
    let rejected = [
        PathBuf::from("note.txt"),
        PathBuf::from("../note.txt"),
        PathBuf::from("/tmp/../note.txt"),
        file.clone(),
        PathBuf::from("/"),
    ];
    for path in rejected {
        assert_eq!(
            client
                .execute(FsRequest::ReadRootOwnedFile { path, max_bytes: 4 })
                .unwrap_err(),
            unsafe_file.clone()
        );
    }
    assert_bytes(client, &file, b"note");

    let absent = PathBuf::from(format!(
        "/forge-clients-absent-root-owned-{}",
        std::process::id()
    ));
    assert_eq!(
        client
            .execute(FsRequest::ReadRootOwnedFile {
                path: absent.join("note.txt"),
                max_bytes: 8,
            })
            .unwrap_err(),
        FsError::NotFound(absent.display().to_string())
    );
}

#[cfg(unix)]
#[test]
fn private_transfer_replacement_keeps_previous_bytes_on_contention_and_refuses_aliases() {
    use std::os::unix::fs::{symlink, PermissionsExt};
    let f = ScopedFs::open("private-transfer");
    let root = f.fresh_dir("root");
    let path = root.join("candidate");
    let write = |bytes: &[u8]| {
        f.client.execute(FsRequest::ReplacePrivateTransfer {
            path: path.clone(),
            bytes: bytes.to_vec(),
        })
    };
    let read = |path: PathBuf| {
        f.client.execute(FsRequest::ReadPrivateTransfer {
            path,
            expected_bytes: 3,
        })
    };
    write(b"old").unwrap();
    let lock = std::fs::File::open(&root).unwrap();
    lock.try_lock().unwrap();
    assert!(write(b"new").is_err());
    assert_eq!(
        read(path.clone()).unwrap(),
        FsResponse::Bytes(b"old".to_vec())
    );
    lock.unlock().unwrap();
    write(b"new").unwrap();
    assert_eq!(
        read(path.clone()).unwrap(),
        FsResponse::Bytes(b"new".to_vec())
    );
    assert!(f
        .client
        .execute(FsRequest::ReadPrivateTransfer {
            path: path.clone(),
            expected_bytes: 4
        })
        .is_err());
    let alias = root.join("hard");
    std::fs::hard_link(&path, &alias).unwrap();
    assert!(read(path.clone()).is_err());
    std::fs::remove_file(&alias).unwrap();
    let outside = f.scope.join("redirected-parent");
    symlink(&root, &outside).unwrap();
    assert!(read(outside.join("candidate")).is_err());
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert!(read(path).is_err());
}
