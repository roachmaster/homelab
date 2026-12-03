//! Recursive copy, skip rules and error effects.

use super::*;

#[test]
fn copy_tree_skips_nested_names_and_does_not_follow_child_symlinks() {
    let fs = ScopedFs::open("copy-tree");
    let root = fs.fresh_dir("tree");
    let client = &fs.client;
    let src = root.join("src");
    let keep = src.join("keep.txt");
    let skip_file = src.join("skip.txt");
    let inner = src.join("nested/inner.txt");
    let hidden = src.join("nested/skip-dir/hidden.txt");
    let stay = src.join("nested/again/stay.txt");
    let nested_skip = src.join("nested/again/skip.txt");
    write_file(client, keep.clone(), b"keep");
    write_file(client, skip_file.clone(), b"skip-me");
    write_file(client, inner.clone(), b"inner");
    write_file(client, hidden.clone(), b"hidden");
    write_file(client, stay.clone(), b"stay");
    write_file(client, nested_skip.clone(), b"nested-skip");
    assert_unit(client, FsRequest::CreateDirAll(src.join("empty")));
    let link_file = src.join("nested/link-file");
    let link_dir = src.join("nested/link-dir");
    assert_unit(
        client,
        FsRequest::SymlinkDir {
            target: keep.clone(),
            link: link_file.clone(),
        },
    );
    assert_unit(
        client,
        FsRequest::SymlinkDir {
            target: src.join("nested/again"),
            link: link_dir.clone(),
        },
    );
    let link_src = root.join("link-src");
    assert_unit(
        client,
        FsRequest::SymlinkDir {
            target: src.clone(),
            link: link_src.clone(),
        },
    );

    let skip = vec!["skip.txt".to_string(), "skip-dir".to_string()];
    assert_eq!(
        client
            .execute(FsRequest::WalkFiles {
                root: src.clone(),
                skip_dirs: vec!["skip-dir".into()],
            })
            .unwrap(),
        FsResponse::Paths(vec![
            keep.clone(),
            src.join("nested/again/skip.txt"),
            stay.clone(),
            inner.clone(),
            skip_file.clone(),
        ])
    );

    let dest = root.join("dest");
    assert_unit(
        client,
        FsRequest::CopyTreeFollowRoot {
            from: src.clone(),
            to: dest.clone(),
            skip_names: skip.clone(),
        },
    );
    assert_copied_tree(client, &dest);
    assert_bool(client, FsRequest::IsDir(dest.join("empty")), true);
    assert_bool(client, FsRequest::Exists(dest.join("skip.txt")), false);
    assert_bool(
        client,
        FsRequest::Exists(dest.join("nested/skip-dir")),
        false,
    );
    assert_bool(
        client,
        FsRequest::Exists(dest.join("nested/again/skip.txt")),
        false,
    );
    assert_bool(
        client,
        FsRequest::Exists(dest.join("nested/link-file")),
        false,
    );
    assert_bool(
        client,
        FsRequest::Exists(dest.join("nested/link-dir")),
        false,
    );
    assert_bytes(client, &keep, b"keep");
    assert_bytes(client, &hidden, b"hidden");
    assert_bytes(client, &nested_skip, b"nested-skip");
    assert_eq!(
        client.execute(FsRequest::ReadLink(link_file)).unwrap(),
        FsResponse::Path(keep.clone())
    );
    assert_eq!(
        client.execute(FsRequest::ReadLink(link_dir)).unwrap(),
        FsResponse::Path(src.join("nested/again"))
    );

    let via_link = root.join("dest-via-link");
    assert_unit(
        client,
        FsRequest::CopyTreeFollowRoot {
            from: link_src,
            to: via_link.clone(),
            skip_names: skip,
        },
    );
    assert_copied_tree(client, &via_link);
    assert_bool(client, FsRequest::IsSymlink(link_src_kept(&root)), true);
}

fn link_src_kept(root: &Path) -> PathBuf {
    root.join("link-src")
}

fn assert_copied_tree(client: &SystemFsClient, dest: &Path) {
    assert_eq!(
        client
            .execute(FsRequest::WalkFiles {
                root: dest.to_path_buf(),
                skip_dirs: Vec::new(),
            })
            .unwrap(),
        FsResponse::Paths(vec![
            dest.join("keep.txt"),
            dest.join("nested/again/stay.txt"),
            dest.join("nested/inner.txt"),
        ])
    );
    assert_bytes(client, dest.join("keep.txt"), b"keep");
    assert_bytes(client, dest.join("nested/again/stay.txt"), b"stay");
    assert_bytes(client, dest.join("nested/inner.txt"), b"inner");
}

#[test]
fn copy_tree_failures_leave_sources_in_place() {
    let fs = ScopedFs::open("copy-fail");
    let root = fs.fresh_dir("tree");
    let client = &fs.client;
    let src = root.join("src");
    let keep = src.join("keep.txt");
    write_file(client, keep.clone(), b"keep");

    let missing = root.join("missing-src");
    let missing_dest = root.join("missing-dest");
    let read_err = fs::read_dir(&missing).unwrap_err();
    assert_io(
        client,
        FsRequest::CopyTreeFollowRoot {
            from: missing.clone(),
            to: missing_dest.clone(),
            skip_names: Vec::new(),
        },
        format!("read_dir {}: {read_err}", missing.display()),
    );
    assert_bool(client, FsRequest::IsDir(missing_dest.clone()), true);
    assert_eq!(
        client.execute(FsRequest::ListDir(missing_dest)).unwrap(),
        FsResponse::Entries(Vec::new())
    );
    assert_bytes(client, &keep, b"keep");

    let blocker = root.join("blocker");
    write_file(client, blocker.clone(), b"block");
    let blocked_dest = blocker.join("out");
    let mkdir_err = fs::create_dir_all(&blocked_dest).unwrap_err();
    assert_io(
        client,
        FsRequest::CopyTreeFollowRoot {
            from: src.clone(),
            to: blocked_dest,
            skip_names: Vec::new(),
        },
        format!(
            "create_dir_all {}: {mkdir_err}",
            blocker.join("out").display()
        ),
    );
    assert_bytes(client, &blocker, b"block");
    assert_bytes(client, &keep, b"keep");

    let nested_src = root.join("nested-src");
    write_file(client, nested_src.join("nested/file.txt"), b"F");
    let nested_dest = root.join("nested-dest");
    write_file(client, nested_dest.join("nested"), b"BLOCK");
    let nested_stop = nested_dest.join("nested");
    let nested_err = fs::create_dir_all(&nested_stop).unwrap_err();
    assert_io(
        client,
        FsRequest::CopyTreeFollowRoot {
            from: nested_src.clone(),
            to: nested_dest.clone(),
            skip_names: Vec::new(),
        },
        format!("create_dir_all {}: {nested_err}", nested_stop.display()),
    );
    assert_bytes(client, nested_src.join("nested/file.txt"), b"F");
    assert_bytes(client, &nested_stop, b"BLOCK");
    assert_bool(client, FsRequest::IsFile(nested_stop), true);

    let only_src = root.join("only-src");
    let only_file = only_src.join("only.txt");
    write_file(client, only_file.clone(), b"O");
    let only_dest = root.join("only-dest");
    assert_unit(client, FsRequest::CreateDirAll(only_dest.join("only.txt")));
    let copy_to = only_dest.join("only.txt");
    let copy_err = fs::copy(&only_file, &copy_to).unwrap_err();
    assert_io(
        client,
        FsRequest::CopyTreeFollowRoot {
            from: only_src,
            to: only_dest,
            skip_names: Vec::new(),
        },
        format!(
            "copy {} -> {}: {copy_err}",
            only_file.display(),
            copy_to.display()
        ),
    );
    assert_bytes(client, &only_file, b"O");
    assert_bool(client, FsRequest::IsDir(copy_to), true);

    let locked = root.join("locked");
    assert_unit(client, FsRequest::CreateDirAll(locked.clone()));
    write_file(client, locked.join("secret.txt"), b"secret");
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
    let _restore = RestoreMode {
        path: locked.clone(),
        mode: 0o755,
    };
    let denied = fs::read_dir(&locked).unwrap_err();
    assert_io(
        client,
        FsRequest::WalkFiles {
            root: locked.clone(),
            skip_dirs: Vec::new(),
        },
        format!("read_dir {}: {denied}", locked.display()),
    );
    assert_io(
        client,
        FsRequest::ListDir(locked.clone()),
        format!("read_dir {}: {denied}", locked.display()),
    );
    let locked_dest = root.join("locked-dest");
    assert_io(
        client,
        FsRequest::CopyTreeFollowRoot {
            from: locked.clone(),
            to: locked_dest.clone(),
            skip_names: Vec::new(),
        },
        format!("read_dir {}: {denied}", locked.display()),
    );
    assert_bool(client, FsRequest::IsDir(locked_dest.clone()), true);
    assert_eq!(
        client.execute(FsRequest::ListDir(locked_dest)).unwrap(),
        FsResponse::Entries(Vec::new())
    );
}
