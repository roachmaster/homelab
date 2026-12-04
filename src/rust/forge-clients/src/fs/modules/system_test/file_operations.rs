//! Typed file updates and preservation on failures.

use super::*;

#[test]
fn file_operations_report_exact_failures_and_preserve_bytes() {
    let fs = ScopedFs::open("ops");
    let root = fs.fresh_dir("root");
    let client = &fs.client;
    let file = root.join("nested/hello.txt");
    write_file(client, file.clone(), b"hello");
    assert_bytes(client, &file, b"hello");
    assert_eq!(
        client.execute(FsRequest::FileLen(file.clone())).unwrap(),
        FsResponse::Len(5)
    );
    write_file(client, file.clone(), b"xy");
    assert_unit(
        client,
        FsRequest::AppendBytes {
            path: file.clone(),
            bytes: b"z".to_vec(),
        },
    );
    assert_bytes(client, &file, b"xyz");
    assert_eq!(
        client.execute(FsRequest::FileLen(file.clone())).unwrap(),
        FsResponse::Len(3)
    );

    let created = root.join("fresh.txt");
    assert_unit(
        client,
        FsRequest::AppendBytes {
            path: created.clone(),
            bytes: b"new".to_vec(),
        },
    );
    assert_bytes(client, &created, b"new");

    let missing = root.join("missing.txt");
    assert_eq!(
        client
            .execute(FsRequest::ReadBytes(missing.clone()))
            .unwrap_err(),
        FsError::NotFound(missing.display().to_string())
    );
    let read_dir_err = fs::read(&root).unwrap_err();
    assert_io(
        client,
        FsRequest::ReadBytes(root.clone()),
        format!("read {}: {read_dir_err}", root.display()),
    );
    assert_bytes(client, &file, b"xyz");

    let write_dir_err = fs::write(&root, b"no").unwrap_err();
    assert_io(
        client,
        FsRequest::WriteBytes {
            path: root.clone(),
            bytes: b"no".to_vec(),
        },
        format!("write {}: {write_dir_err}", root.display()),
    );
    assert_bool(client, FsRequest::IsDir(root.clone()), true);

    let child = file.join("child.txt");
    let parent_err = fs::create_dir_all(child.parent().unwrap()).unwrap_err();
    assert_io(
        client,
        FsRequest::WriteBytes {
            path: child.clone(),
            bytes: b"no".to_vec(),
        },
        format!("create_dir_all {}: {parent_err}", file.display()),
    );
    assert_bytes(client, &file, b"xyz");
    assert_bool(client, FsRequest::Exists(child), false);

    let append_err = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&root)
        .unwrap_err();
    assert_io(
        client,
        FsRequest::AppendBytes {
            path: root.clone(),
            bytes: b"no".to_vec(),
        },
        format!("open append {}: {append_err}", root.display()),
    );
    assert_bytes(client, &file, b"xyz");

    let copied = root.join("copied.txt");
    write_file(client, copied.clone(), b"old");
    assert_unit(
        client,
        FsRequest::CopyFile {
            from: file.clone(),
            to: copied.clone(),
        },
    );
    assert_bytes(client, &copied, b"xyz");
    assert_bytes(client, &file, b"xyz");

    let ghost = root.join("made-parent/out.txt");
    let actual = client
        .execute(FsRequest::CopyFile {
            from: missing.clone(),
            to: ghost.clone(),
        })
        .unwrap_err();
    let copy_err = fs::copy(&missing, &ghost).unwrap_err();
    assert_eq!(
        actual,
        FsError::Io(format!(
            "copy {} -> {}: {copy_err}",
            missing.display(),
            ghost.display()
        ))
    );
    assert_bool(
        client,
        FsRequest::IsDir(ghost.parent().unwrap().to_path_buf()),
        true,
    );
    assert_bool(client, FsRequest::Exists(ghost.clone()), false);

    let bad_copy = file.join("out.txt");
    let bad_parent = fs::create_dir_all(bad_copy.parent().unwrap()).unwrap_err();
    assert_io(
        client,
        FsRequest::CopyFile {
            from: copied.clone(),
            to: bad_copy,
        },
        format!("create_dir_all {}: {bad_parent}", file.display()),
    );
    assert_bytes(client, &copied, b"xyz");

    let renamed = root.join("renamed.txt");
    write_file(client, renamed.clone(), b"replaced");
    assert_unit(
        client,
        FsRequest::Rename {
            from: copied.clone(),
            to: renamed.clone(),
        },
    );
    assert_bool(client, FsRequest::Exists(copied), false);
    assert_bytes(client, &renamed, b"xyz");

    let rename_missing = client
        .execute(FsRequest::Rename {
            from: missing.clone(),
            to: ghost.clone(),
        })
        .unwrap_err();
    let rename_err = fs::rename(&missing, &ghost).unwrap_err();
    assert_eq!(
        rename_missing,
        FsError::Io(format!(
            "rename {} -> {}: {rename_err}",
            missing.display(),
            ghost.display()
        ))
    );
    assert_bool(client, FsRequest::Exists(ghost), false);

    let parked = file.join("parked.txt");
    let park_err = fs::create_dir_all(parked.parent().unwrap()).unwrap_err();
    assert_io(
        client,
        FsRequest::Rename {
            from: renamed.clone(),
            to: parked,
        },
        format!("create_dir_all {}: {park_err}", file.display()),
    );
    assert_bytes(client, &renamed, b"xyz");

    let dir = root.join("empty-dir");
    let dir_file = dir.join("keep.txt");
    write_file(client, dir_file.clone(), b"dir");
    let moved_dir = root.join("moved-dir");
    assert_unit(
        client,
        FsRequest::Rename {
            from: dir.clone(),
            to: moved_dir.clone(),
        },
    );
    assert_bool(client, FsRequest::Exists(dir), false);
    assert_bytes(client, moved_dir.join("keep.txt"), b"dir");

    let mkdir_file_err = fs::create_dir_all(&file).unwrap_err();
    assert_io(
        client,
        FsRequest::CreateDirAll(file.clone()),
        format!("create_dir_all {}: {mkdir_file_err}", file.display()),
    );
    assert_bytes(client, &file, b"xyz");

    let temp_err = fs::create_dir_all(&file).unwrap_err();
    assert_io(
        client,
        FsRequest::CreateTempDir {
            parent: Some(file.clone()),
            prefix: "nope".into(),
        },
        format!("mkdir {}: {temp_err}", file.display()),
    );
    assert_bytes(client, &file, b"xyz");

    assert_unit(client, FsRequest::RemoveFile(created.clone()));
    assert_bool(client, FsRequest::Exists(created.clone()), false);
    assert_unit(client, FsRequest::RemoveFile(created));

    let remove_dir_err = fs::remove_file(&moved_dir).unwrap_err();
    assert_io(
        client,
        FsRequest::RemoveFile(moved_dir.clone()),
        format!("remove_file {}: {remove_dir_err}", moved_dir.display()),
    );
    assert_bool(client, FsRequest::IsDir(moved_dir.clone()), true);

    let inner = moved_dir.join("inner");
    assert_unit(client, FsRequest::CreateDirAll(inner.clone()));
    let nonempty_err = fs::remove_dir(&moved_dir).unwrap_err();
    assert_io(
        client,
        FsRequest::RemoveDir(moved_dir.clone()),
        format!("remove_dir {}: {nonempty_err}", moved_dir.display()),
    );
    assert_bytes(client, moved_dir.join("keep.txt"), b"dir");
    assert_unit(client, FsRequest::RemoveDir(inner.clone()));
    assert_bool(client, FsRequest::Exists(inner), false);
    assert_unit(client, FsRequest::RemoveFile(moved_dir.join("keep.txt")));
    assert_unit(client, FsRequest::RemoveDir(moved_dir.clone()));
    assert_bool(client, FsRequest::Exists(moved_dir.clone()), false);
    let missing_dir_err = fs::remove_dir(&moved_dir).unwrap_err();
    assert_io(
        client,
        FsRequest::RemoveDir(moved_dir.clone()),
        format!("remove_dir {}: {missing_dir_err}", moved_dir.display()),
    );
    let file_as_dir_err = fs::remove_dir(&file).unwrap_err();
    assert_io(
        client,
        FsRequest::RemoveDir(file.clone()),
        format!("remove_dir {}: {file_as_dir_err}", file.display()),
    );
    assert_bytes(client, &file, b"xyz");

    let leaf = root.join("tree/sub/leaf.txt");
    write_file(client, leaf, b"leaf");
    assert_unit(client, FsRequest::RemoveDirAll(root.join("tree")));
    assert_bool(client, FsRequest::Exists(root.join("tree")), false);
    assert_unit(client, FsRequest::RemoveDirAll(root.join("tree")));
    let remove_file_tree_err = fs::remove_dir_all(&file).unwrap_err();
    assert_io(
        client,
        FsRequest::RemoveDirAll(file.clone()),
        format!("remove_dir_all {}: {remove_file_tree_err}", file.display()),
    );
    assert_bytes(client, &file, b"xyz");

    let meta_err = fs::metadata(&missing).unwrap_err();
    assert_io(
        client,
        FsRequest::FileLen(missing),
        format!(
            "metadata {}: {meta_err}",
            root.join("missing.txt").display()
        ),
    );
}
