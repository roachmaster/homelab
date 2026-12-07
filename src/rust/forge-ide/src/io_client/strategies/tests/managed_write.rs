use super::super::managed_write::{
    create_file, now_ms, receipt_name, revision, ManagedWriter, Publication, Record, WriteError,
    CANDIDATE, PENDING, UNDO_MS,
};
use crate::managed_edit::{WriteIntent, WriteOutcome, WriteRequest};
use crate::source::digest;
use std::{
    fs,
    os::unix::fs::{DirBuilderExt as _, PermissionsExt as _},
    path::PathBuf,
    sync::atomic::{AtomicUsize, Ordering},
};

const ORIGINAL: &str = "first\r\nbase café\r\nlast\r\n";
const EDITED: &str = "first\r\nchanged café\r\nlast\r\n";

/// ManagedWriter deliberately refuses to open as root: the ownership
/// checks it enforces are meaningless for uid 0, so the managed-write
/// safety model collapses. The behavior tests therefore only run as a
/// non-root user; `refuses_to_open_as_root` pins the refusal itself.
/// Returns true when the caller should skip the test.
fn skip_when_root() -> bool {
    if nix::unistd::geteuid().is_root() {
        eprintln!("skipping: managed-write tests require a non-root user");
        return true;
    }
    false
}

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        static SEQUENCE: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "forge-managed-write-{}-{}-{}",
            std::process::id(),
            now_ms().unwrap(),
            SEQUENCE.fetch_add(1, Ordering::Relaxed)
        ));
        fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
        fs::write(path.join("Makefile"), ORIGINAL).unwrap();
        fs::set_permissions(path.join("Makefile"), fs::Permissions::from_mode(0o600)).unwrap();
        Self(path)
    }
    fn writer(&self) -> ManagedWriter {
        ManagedWriter::open(&self.0).unwrap()
    }
    fn contents(&self) -> String {
        fs::read_to_string(self.0.join("Makefile")).unwrap()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn apply(writer: &ManagedWriter, operation: &str) -> WriteRequest {
    WriteRequest {
        owner: "session-one".into(),
        operation: operation.into(),
        expires_unix_ms: now_ms().unwrap() + 60_000,
        intent: WriteIntent::Apply {
            proposal: "proposal-one".into(),
            path: "Makefile".into(),
            expected: writer
                .base_revision("Makefile", digest(ORIGINAL.as_bytes()))
                .unwrap(),
            byte_start: "first\r\n".len() as u32,
            byte_end: "first\r\nbase café\r\n".len() as u32,
            replacement: "changed café\r\n".into(),
        },
    }
}

fn undo(operation: &str, owner: &str) -> WriteRequest {
    WriteRequest {
        owner: owner.into(),
        operation: operation.into(),
        expires_unix_ms: now_ms().unwrap() + 60_000,
        intent: WriteIntent::Undo {
            applied_operation: "apply-one".into(),
        },
    }
}

#[test]
fn refuses_undo_after_the_receipts_eligibility_window() {
    if skip_when_root() {
        return;
    }
    let fixture = Fixture::new();
    let writer = fixture.writer();
    let applied = writer.execute(apply(&writer, "apply-one")).unwrap();
    assert!(applied.undo_until_unix_ms.unwrap() > now_ms().unwrap());
    let name = receipt_name("apply-one");
    let mut record = writer.read_record(&name).unwrap().unwrap();
    record.recorded_ms = now_ms().unwrap() - UNDO_MS;
    writer.save(&name, &record).unwrap();
    assert!(matches!(
        writer.execute(undo("undo-expired", "session-one")),
        Err(WriteError::Invalid)
    ));
    assert_eq!(fixture.contents(), EDITED);
}

#[test]
fn applies_once_and_undoes_exact_bytes_after_reopening() {
    if skip_when_root() {
        return;
    }
    let f = Fixture::new();
    fs::set_permissions(f.0.join("Makefile"), fs::Permissions::from_mode(0o750)).unwrap();
    let writer = f.writer();
    let request = apply(&writer, "apply-one");
    let published = writer.execute(request.clone()).unwrap();
    assert_eq!(
        published.outcome,
        WriteOutcome::Applied {
            digest: digest(EDITED.as_bytes())
        }
    );
    assert_eq!(f.contents(), EDITED);
    assert_eq!(
        fs::metadata(f.0.join("Makefile"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o750
    );
    let conflicting_reuse = WriteRequest {
        expires_unix_ms: request.expires_unix_ms + 1,
        ..request.clone()
    };
    assert!(matches!(
        writer.execute(conflicting_reuse),
        Err(WriteError::Invalid)
    ));
    drop(writer);

    let writer = f.writer();
    assert_eq!(
        writer.status("session-one", "apply-one").unwrap(),
        Some(published.clone())
    );
    assert_eq!(writer.status("another-session", "apply-one").unwrap(), None);
    assert_eq!(writer.execute(request.clone()).unwrap(), published);
    assert!(matches!(
        writer.execute(undo("unauthorized-undo", "another-session")),
        Err(WriteError::Invalid)
    ));
    let rollback = undo("undo-one", "session-one");
    let reversed = writer.execute(rollback.clone()).unwrap();
    assert_eq!(
        reversed.outcome,
        WriteOutcome::Reverted {
            digest: digest(ORIGINAL.as_bytes())
        }
    );
    assert_eq!(writer.execute(rollback).unwrap(), reversed);
    assert_eq!(writer.execute(request).unwrap(), published);
    assert_eq!(f.contents(), ORIGINAL);
}

#[test]
fn rejects_same_bytes_in_a_replacement_inode_and_blocks_undo_after_drift() {
    if skip_when_root() {
        return;
    }
    let f = Fixture::new();
    let writer = f.writer();
    let first = apply(&writer, "stale");
    fs::write(f.0.join("external"), ORIGINAL).unwrap();
    fs::set_permissions(f.0.join("external"), fs::Permissions::from_mode(0o600)).unwrap();
    fs::rename(f.0.join("external"), f.0.join("Makefile")).unwrap();
    assert_eq!(
        writer.execute(first.clone()).unwrap().outcome,
        WriteOutcome::Conflict
    );
    assert_eq!(
        writer.execute(first).unwrap().outcome,
        WriteOutcome::Conflict
    );
    assert_eq!(f.contents(), ORIGINAL);

    writer.execute(apply(&writer, "apply-one")).unwrap();
    fs::write(f.0.join("Makefile"), "intervening edit\n").unwrap();
    assert_eq!(
        writer
            .execute(undo("undo-one", "session-one"))
            .unwrap()
            .outcome,
        WriteOutcome::Conflict
    );
    assert_eq!(f.contents(), "intervening edit\n");
}

#[test]
fn recovers_both_sides_of_a_lost_publication_receipt() {
    if skip_when_root() {
        return;
    }
    for published in [false, true] {
        let f = Fixture::new();
        let writer = f.writer();
        let request = apply(&writer, "lost");
        let (parent, name) = writer.file_location("Makefile").unwrap();
        let current = writer.current(&parent, &name).unwrap();
        let candidate =
            create_file(&writer.journal, CANDIDATE, EDITED.as_bytes(), current.mode).unwrap();
        let after = revision(&candidate.metadata().unwrap(), EDITED.as_bytes());
        let pending = Record {
            request: request.clone(),
            recorded_ms: now_ms().unwrap(),
            outcome: None,
            publication: Some(Publication {
                path: "Makefile".into(),
                before: current.revision,
                after,
                before_image: Some(current.text),
            }),
        };
        writer.save(PENDING, &pending).unwrap();
        if published {
            writer.journal.rename(CANDIDATE, &parent, &name).unwrap();
        }
        drop(writer);

        let writer = f.writer();
        let outcome = if published {
            WriteOutcome::Applied {
                digest: digest(EDITED.as_bytes()),
            }
        } else {
            WriteOutcome::Unpublished
        };
        assert_eq!(
            writer
                .status("session-one", "lost")
                .unwrap()
                .unwrap()
                .outcome,
            outcome
        );
        assert_eq!(writer.execute(request).unwrap().outcome, outcome);
        assert_eq!(f.contents(), if published { EDITED } else { ORIGINAL });
        assert!(writer.read_record(PENDING).unwrap().is_none());
    }
}

#[test]
fn rejects_unmanaged_roots_symlinks_wrong_line_endings_and_competing_writers() {
    if skip_when_root() {
        return;
    }
    let f = Fixture::new();
    fs::set_permissions(&f.0, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(matches!(
        ManagedWriter::open(&f.0),
        Err(WriteError::Unmanaged)
    ));
    fs::set_permissions(&f.0, fs::Permissions::from_mode(0o700)).unwrap();
    let writer = f.writer();
    std::os::unix::fs::symlink("Makefile", f.0.join("linked")).unwrap();
    assert!(writer
        .base_revision("linked", digest(ORIGINAL.as_bytes()))
        .is_err());
    assert!(writer
        .base_revision("../outside", digest(ORIGINAL.as_bytes()))
        .is_err());
    let mut wrong_ending = apply(&writer, "wrong-ending");
    if let WriteIntent::Apply { replacement, .. } = &mut wrong_ending.intent {
        *replacement = "wrong ending\n".into();
    }
    assert!(matches!(
        writer.execute(wrong_ending),
        Err(WriteError::Invalid)
    ));
    let request = apply(&writer, "apply-one");
    let lock = writer.lock().unwrap();
    assert!(matches!(
        f.writer().execute(request.clone()),
        Err(WriteError::Busy)
    ));
    drop(lock);
    writer.execute(request).unwrap();
    assert_eq!(f.contents(), EDITED);
}

#[test]
fn refuses_to_open_as_root() {
    let fixture = Fixture::new();
    match ManagedWriter::open(&fixture.0) {
        Err(WriteError::Unmanaged) => {
            assert!(
                nix::unistd::geteuid().is_root(),
                "open refused a non-root user"
            );
        }
        Ok(_) => {
            assert!(
                !nix::unistd::geteuid().is_root(),
                "open accepted the root user"
            );
        }
        Err(other) => panic!("unexpected open error: {other:?}"),
    }
}
