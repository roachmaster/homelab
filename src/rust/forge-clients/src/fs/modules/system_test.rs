use super::*;
use crate::fs::modules::memory::MemoryFsClient;
use crate::fs::modules::spy::{spy_fs, FsSpyRecorder};
use std::time::{SystemTime, UNIX_EPOCH};

#[test]
fn fs_config_validates_purely() {
    assert!(FsConfig::default().validate().is_ok());
    assert!(FsConfig::with_root("/srv/forge").validate().is_ok());
    assert!(FsConfig::with_root("relative/path").validate().is_err());
    assert!(FsConfig::with_root("/srv/../etc").validate().is_err());
}

#[test]
fn system_fs_client_handles_files_walks_and_temp_dirs() {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let client = SystemFsClient::default();
    let base = match client
        .execute(FsRequest::CreateTempDir {
            parent: None,
            prefix: format!("forge-clients-fs-{nanos}"),
        })
        .unwrap()
    {
        FsResponse::Path(p) => p,
        other => panic!("unexpected CreateTempDir response: {other:?}"),
    };

    let file = base.join("nested/hello.txt");
    client
        .execute(FsRequest::WriteBytes {
            path: file.clone(),
            bytes: b"hello".to_vec(),
        })
        .unwrap();
    client
        .execute(FsRequest::AppendBytes {
            path: file.clone(),
            bytes: b"-world".to_vec(),
        })
        .unwrap();
    assert_eq!(
        client.execute(FsRequest::ReadBytes(file.clone())).unwrap(),
        FsResponse::Bytes(b"hello-world".to_vec())
    );
    assert_eq!(
        client.execute(FsRequest::IsFile(file.clone())).unwrap(),
        FsResponse::Bool(true)
    );
    assert_eq!(
        client
            .execute(FsRequest::WalkFiles {
                root: base.clone(),
                skip_dirs: vec![".git".into()],
            })
            .unwrap(),
        FsResponse::Paths(vec![file])
    );
    client.execute(FsRequest::RemoveDirAll(base)).unwrap();
}

#[test]
fn memory_and_spy_fs_record_operations() {
    let mem = MemoryFsClient::new();
    mem.seed_file("/mem/a.txt", b"one");
    let rec = FsSpyRecorder::default();
    let spy = spy_fs(mem, rec.clone());

    assert_eq!(
        spy.execute(FsRequest::ReadBytes("/mem/a.txt".into()))
            .unwrap(),
        FsResponse::Bytes(b"one".to_vec())
    );
    assert!(matches!(
        spy.execute(FsRequest::ReadBytes("/mem/missing.txt".into())),
        Err(FsError::NotFound(_))
    ));
    let entries = rec.entries();
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0].seq, 1);
    assert_eq!(entries[1].seq, 2);
    assert!(entries[1].outcome.is_err());
}
