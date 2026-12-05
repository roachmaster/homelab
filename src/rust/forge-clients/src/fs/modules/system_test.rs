use super::*;
use crate::fs::modules::memory::MemoryFsClient;
use crate::fs::modules::spy::{spy_fs, FsSpyRecorder};
use std::fs::{self, OpenOptions};
use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

const SCOPED_ROOT: &str = "/srv/forge";

fn unique_label(prefix: &str) -> String {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    format!("{prefix}-{nanos}-{seq}-{}", std::process::id())
}

struct RestoreMode {
    path: PathBuf,
    mode: u32,
}

impl Drop for RestoreMode {
    fn drop(&mut self) {
        let _ = fs::set_permissions(&self.path, fs::Permissions::from_mode(self.mode));
    }
}

struct ScopedFs {
    client: SystemFsClient,
    scope: PathBuf,
}

impl ScopedFs {
    fn open(label: &str) -> Self {
        let client = SystemFsClient::new(FsConfig::with_root(SCOPED_ROOT));
        assert_eq!(client.config(), &FsConfig::with_root(SCOPED_ROOT));
        let scope = std::env::temp_dir().join(unique_label(label));
        assert_eq!(
            client
                .execute(FsRequest::CreateDirAll(scope.clone()))
                .unwrap(),
            FsResponse::Unit
        );
        Self { client, scope }
    }

    fn fresh_dir(&self, prefix: &str) -> PathBuf {
        let path = match self
            .client
            .execute(FsRequest::CreateTempDir {
                parent: Some(self.scope.clone()),
                prefix: prefix.to_string(),
            })
            .unwrap()
        {
            FsResponse::Path(path) => path,
            other => panic!("unexpected CreateTempDir response: {other:?}"),
        };
        assert_eq!(path.parent(), Some(self.scope.as_path()));
        let name = path.file_name().and_then(|name| name.to_str()).unwrap();
        assert!(name.starts_with(&format!("{prefix}-{}-", std::process::id())));
        assert_eq!(
            self.client.execute(FsRequest::IsDir(path.clone())).unwrap(),
            FsResponse::Bool(true)
        );
        path
    }
}

impl Drop for ScopedFs {
    fn drop(&mut self) {
        let _ = self
            .client
            .execute(FsRequest::RemoveDirAll(self.scope.clone()));
    }
}

#[track_caller]
fn assert_unit(client: &SystemFsClient, request: FsRequest) {
    assert_eq!(client.execute(request).unwrap(), FsResponse::Unit);
}

#[track_caller]
fn assert_bool(client: &SystemFsClient, request: FsRequest, expected: bool) {
    assert_eq!(client.execute(request).unwrap(), FsResponse::Bool(expected));
}

#[track_caller]
fn assert_bytes(client: &SystemFsClient, path: impl Into<PathBuf>, expected: &[u8]) {
    assert_eq!(
        client.execute(FsRequest::ReadBytes(path.into())).unwrap(),
        FsResponse::Bytes(expected.to_vec())
    );
}

#[track_caller]
fn assert_io(client: &SystemFsClient, request: FsRequest, detail: String) {
    assert_eq!(client.execute(request).unwrap_err(), FsError::Io(detail));
}

fn write_file(client: &SystemFsClient, path: PathBuf, bytes: &[u8]) {
    assert_unit(
        client,
        FsRequest::WriteBytes {
            path,
            bytes: bytes.to_vec(),
        },
    );
}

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

#[path = "system_test/copy_tree.rs"]
mod copy_tree;
#[cfg(all(target_os = "linux", target_env = "gnu"))]
#[path = "system_test/protected_publish.rs"]
mod protected_publish;

#[path = "system_test/file_operations.rs"]
mod file_operations;

#[path = "system_test/inspection.rs"]
mod inspection;

#[cfg(all(target_os = "linux", target_env = "gnu"))]
#[path = "system_test/directory_publication.rs"]
mod directory_publication;
