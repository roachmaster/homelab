//! Create-once protected report publication. Owned fixtures only.

use super::*;

fn publish(path: PathBuf, bytes: &[u8], max_bytes: usize) -> FsRequest {
    FsRequest::PublishProtectedReport {
        path,
        bytes: bytes.to_vec(),
        max_bytes,
    }
}

const REFUSAL: &str = "expected a protected root-owned file";

#[test]
#[ignore = "requires a root runner and a protected TMPDIR"]
fn concurrent_publication_leaves_one_complete_protected_report() {
    let fixture = ScopedFs::open("forge-protected-fs-test");
    let path = fixture.scope.join("probe.json");
    let rendezvous = std::sync::Barrier::new(2);
    let responses = std::thread::scope(|scope| {
        let writer = |word: &'static [u8]| {
            let client = &fixture.client;
            let path = path.clone();
            let rendezvous = &rendezvous;
            scope.spawn(move || {
                rendezvous.wait();
                client.execute(publish(path, word, 8))
            })
        };
        let first = writer(b"first");
        let second = writer(b"second");
        [first.join().unwrap(), second.join().unwrap()]
    });
    assert_eq!(responses.iter().filter(|result| result.is_ok()).count(), 1);
    let expected = if responses[0].is_ok() {
        b"first".as_slice()
    } else {
        b"second".as_slice()
    };
    assert_eq!(
        fixture
            .client
            .execute(FsRequest::ReadConfirmedProtectedReport {
                path: path.clone(),
                max_bytes: 8,
            })
            .unwrap(),
        FsResponse::Bytes(expected.to_vec())
    );
    assert_eq!(
        fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert_eq!(
        fixture
            .client
            .execute(FsRequest::ListDir(fixture.scope.clone()))
            .unwrap(),
        FsResponse::Entries(vec!["probe.json".into()])
    );
}

#[test]
fn publish_protected_report_rejects_malformed_paths() {
    let fs = ScopedFs::open("publish-malformed");
    let root = fs.fresh_dir("owned");
    let client = &fs.client;
    let outside = fs.scope.join("outside-report.txt");
    let escaped = PathBuf::from(format!(
        "/forge-clients-publish-escaped-report-{}",
        std::process::id()
    ));
    let relative = PathBuf::from(format!("forge-clients-publish-{}.txt", std::process::id()));
    let malformed = [
        relative.clone(),
        PathBuf::from(format!(
            "../forge-clients-publish-{}.txt",
            std::process::id()
        )),
        root.join("../outside-report.txt"),
        root.join("nested/../../outside-report.txt"),
        PathBuf::from(format!(
            "/tmp/../forge-clients-publish-escaped-report-{}",
            std::process::id()
        )),
        root.join("."),
    ];

    for path in malformed {
        assert_eq!(
            client.execute(publish(path, b"nope", 64)).unwrap_err(),
            FsError::Io(REFUSAL.into())
        );
    }

    assert_bool(client, FsRequest::Exists(outside), false);
    assert_bool(client, FsRequest::Exists(escaped), false);
    assert_bool(client, FsRequest::Exists(relative), false);
    assert_bool(client, FsRequest::Exists(root.join("report.txt")), false);
    let entries = match client.execute(FsRequest::ListDir(root.clone())).unwrap() {
        FsResponse::Entries(entries) => entries,
        other => panic!("unexpected ListDir response: {other:?}"),
    };
    assert!(entries.is_empty(), "malformed publish left {entries:?}");
}

#[test]
fn publish_protected_report_refuses_unprotected_and_symlink_paths() {
    let fs = ScopedFs::open("publish-refuse");
    let root = fs.fresh_dir("owned");
    let client = &fs.client;
    let canary_dir = fs.fresh_dir("canary");
    let canary = canary_dir.join("secret.txt");
    write_file(client, canary.clone(), b"secret");
    let escape = root.join("escape");
    symlink(&canary_dir, &escape).unwrap();
    let through_link = escape.join("secret.txt");
    let dest_link = root.join("report.txt");
    symlink(&canary, &dest_link).unwrap();

    assert_eq!(
        client
            .execute(publish(root.join("new.txt"), b"body", 1))
            .unwrap_err(),
        FsError::Io(REFUSAL.into())
    );
    assert_eq!(
        client
            .execute(publish(through_link, b"pwned", 64))
            .unwrap_err(),
        FsError::Io(REFUSAL.into())
    );
    assert_eq!(
        client
            .execute(publish(dest_link, b"pwned", 64))
            .unwrap_err(),
        FsError::Io(REFUSAL.into())
    );
    assert_eq!(
        client
            .execute(publish(root.join("missing/report.txt"), b"body", 64))
            .unwrap_err(),
        FsError::Io(REFUSAL.into())
    );

    assert_bytes(client, &canary, b"secret");
    assert_bool(client, FsRequest::Exists(root.join("new.txt")), false);
    assert_bool(client, FsRequest::Exists(root.join("missing")), false);
    assert_bool(client, FsRequest::IsSymlink(escape), true);
    assert_bool(client, FsRequest::IsSymlink(root.join("report.txt")), true);
    let entries = match client.execute(FsRequest::ListDir(root)).unwrap() {
        FsResponse::Entries(entries) => entries,
        other => panic!("unexpected ListDir response: {other:?}"),
    };
    assert_eq!(
        entries,
        vec!["escape".to_string(), "report.txt".to_string()]
    );
}

#[test]
fn publish_protected_report_preserves_existing_file() {
    let fs = ScopedFs::open("publish-existing");
    let root = fs.fresh_dir("owned");
    let client = &fs.client;
    let report = root.join("report.txt");
    write_file(client, report.clone(), b"original");
    write_file(client, root.join("plain.txt"), b"plain");

    assert_eq!(
        client
            .execute(publish(report.clone(), b"replacement", 64))
            .unwrap_err(),
        FsError::Io(REFUSAL.into())
    );
    assert_bytes(client, &report, b"original");
    assert_bytes(client, root.join("plain.txt"), b"plain");
    let entries = match client.execute(FsRequest::ListDir(root)).unwrap() {
        FsResponse::Entries(entries) => entries,
        other => panic!("unexpected ListDir response: {other:?}"),
    };
    assert_eq!(
        entries,
        vec!["plain.txt".to_string(), "report.txt".to_string()]
    );
}

#[test]
fn memory_publish_protected_report_is_create_once() {
    let mem = MemoryFsClient::new();
    mem.seed_protected_dir("/protected/reports");
    mem.seed_file("/protected/reports/report.txt", b"original");
    mem.seed_dir("/owned");
    mem.seed_dir("/owned/reports");
    let report = PathBuf::from("/protected/reports/report.txt");

    assert_eq!(
        mem.execute(publish(report.clone(), b"replacement", 64))
            .unwrap_err(),
        FsError::Io("protected report already exists".into())
    );
    assert_eq!(
        mem.execute(FsRequest::ReadBytes(report.clone())).unwrap(),
        FsResponse::Bytes(b"original".to_vec())
    );

    assert!(mem
        .execute(FsRequest::ReadConfirmedProtectedReport {
            path: report.clone(),
            max_bytes: 64,
        })
        .is_err());

    let created = PathBuf::from("/protected/reports/created.txt");
    assert_eq!(
        mem.execute(publish(created.clone(), b"body", 4)).unwrap(),
        FsResponse::Unit
    );
    assert_eq!(
        mem.execute(FsRequest::ReadRootOwnedFile {
            path: created.clone(),
            max_bytes: 4,
        })
        .unwrap(),
        FsResponse::Bytes(b"body".to_vec())
    );
    assert_eq!(
        mem.execute(publish(created.clone(), b"other", 8))
            .unwrap_err(),
        FsError::Io("protected report already exists".into())
    );
    assert_eq!(
        mem.execute(FsRequest::ReadBytes(created)).unwrap(),
        FsResponse::Bytes(b"body".to_vec())
    );

    let malformed = [
        PathBuf::from("relative.txt"),
        PathBuf::from("/protected/../escape.txt"),
        PathBuf::from("/protected/reports/."),
    ];
    for path in malformed {
        assert_eq!(
            mem.execute(publish(path, b"nope", 8)).unwrap_err(),
            FsError::Io(REFUSAL.into())
        );
    }
    assert!(matches!(
        mem.execute(publish(PathBuf::from("/missing/report.txt"), b"nope", 8)),
        Err(FsError::NotFound(_))
    ));
    assert_eq!(
        mem.execute(publish(
            PathBuf::from("/owned/reports/report.txt"),
            b"nope",
            8
        ))
        .unwrap_err(),
        FsError::Io(REFUSAL.into())
    );
    assert_eq!(
        mem.execute(publish(
            PathBuf::from("/protected/reports/big.txt"),
            b"abcdef",
            3
        ))
        .unwrap_err(),
        FsError::Io(REFUSAL.into())
    );
    assert!(matches!(
        mem.execute(FsRequest::ReadBytes("/protected/reports/big.txt".into())),
        Err(FsError::NotFound(_))
    ));
    assert!(matches!(
        mem.execute(FsRequest::ReadBytes("/protected/../escape.txt".into())),
        Err(FsError::NotFound(_))
    ));

    mem.execute(FsRequest::SymlinkDir {
        target: PathBuf::from("/owned/reports"),
        link: PathBuf::from("/protected/reports/alias"),
    })
    .unwrap();
    assert_eq!(
        mem.execute(publish(
            PathBuf::from("/protected/reports/alias/secret.txt"),
            b"pwned",
            8
        ))
        .unwrap_err(),
        FsError::Io(REFUSAL.into())
    );
    assert!(matches!(
        mem.execute(FsRequest::ReadBytes("/owned/reports/secret.txt".into())),
        Err(FsError::NotFound(_))
    ));

    let recorded = mem.recorded_requests();
    assert!(recorded.iter().any(|request| matches!(
        request,
        FsRequest::PublishProtectedReport { path, .. } if path == &report
    )));
}
