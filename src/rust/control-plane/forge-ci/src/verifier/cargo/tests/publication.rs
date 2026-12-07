use super::super::publication::*;
use crate::verifier::filesystem::{atomic_json, canonical, digest, read_owned, write_new};
use serde_json::{json, Value};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
struct Fixture {
    root: PathBuf,
    entry: PathBuf,
    uid: u32,
    gid: u32,
    old: Vec<u8>,
    pointer: Pointer,
    action: String,
}
impl Fixture {
    fn new() -> Self {
        let root =
            std::env::temp_dir().join(format!("native-cache-journal-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&root).unwrap();
        fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
        let entry = root.join("entry");
        fs::create_dir(&entry).unwrap();
        fs::set_permissions(&entry, fs::Permissions::from_mode(0o700)).unwrap();
        let uid = nix::unistd::geteuid().as_raw();
        let gid = nix::unistd::getegid().as_raw();
        let action = uuid::Uuid::new_v4().to_string();
        let old_pointer = Pointer {
            snapshot_id: format!("1-{}", uuid::Uuid::new_v4()),
            published_at_ns: 1,
            total_bytes: 12,
            file_count: 1,
        };
        let old = format!("{}\n", serde_json::to_string_pretty(&old_pointer).unwrap()).into_bytes();
        write_new(&entry.join("current.json"), &old, uid, gid, 0o600).unwrap();
        write_new(
            &entry.join("last_used.json"),
            b"{\"last_used_at_ns\": 9}\n",
            uid,
            gid,
            0o600,
        )
        .unwrap();
        fs::create_dir(entry.join(old_pointer.snapshot_id)).unwrap();
        let pointer = Pointer {
            snapshot_id: format!("2-{action}"),
            published_at_ns: 2,
            total_bytes: 13,
            file_count: 1,
        };
        fs::create_dir(entry.join(&pointer.snapshot_id)).unwrap();
        for item in fs::read_dir(&entry).unwrap().flatten() {
            if item.path().is_dir() {
                fs::set_permissions(item.path(), fs::Permissions::from_mode(0o700)).unwrap();
            }
        }
        Self {
            root,
            entry,
            uid,
            gid,
            old,
            pointer,
            action,
        }
    }
    fn publication(&self) -> Publication {
        Publication::prepare(
            &self.entry,
            self.pointer.clone(),
            &self.action,
            self.uid,
            self.gid,
        )
        .unwrap()
    }
    fn result(&self) -> Value {
        json!({"action_id":self.action,"status":"passed","cleanup_confirmed":true,"candidate_commit":"unchanged","checks":[{"returncode":0}],"cache":{"publish_status":"published"}})
    }
    fn result_path(&self) -> PathBuf {
        self.root.join(format!("{}.json", self.action))
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}
#[test]
fn interrupted_publication_restores_exact_beforeimages_and_downgrades_only_matching_provisional_success(
) {
    let f = Fixture::new();
    let _p = f.publication();
    let mut j = read_journal(&f.entry, f.uid).unwrap();
    let result = f.result();
    j.result = Some(ResultBinding {
        path: f.result_path(),
        sha256: digest(&canonical(&result)),
    });
    save(&f.entry, &j, f.uid, f.gid).unwrap();
    atomic_json(
        &f.entry.join("current.json"),
        &serde_json::to_value(&f.pointer).unwrap(),
        f.uid,
        f.gid,
    )
    .unwrap();
    atomic_json(&f.result_path(), &result, f.uid, f.gid).unwrap();
    recover(&f.entry, f.uid, f.gid).unwrap();
    assert_eq!(fs::read(f.entry.join("current.json")).unwrap(), f.old);
    assert_eq!(
        fs::read(f.entry.join("last_used.json")).unwrap(),
        b"{\"last_used_at_ns\": 9}\n"
    );
    let result: Value = strict(&read_owned(&f.result_path(), f.uid, 10000).unwrap()).unwrap();
    assert_eq!(result["status"], "failed");
    assert_eq!(result["cleanup_confirmed"], true);
    assert_eq!(result["candidate_commit"], "unchanged");
    assert_eq!(result["cache"]["publish_status"], "rolled_back");
    assert!(!f.entry.join(&f.pointer.snapshot_id).exists());
    assert!(!f.entry.join(JOURNAL).exists());
}
#[test]
fn conflicting_receipt_is_preserved_after_cache_beforeimages_restored() {
    let f = Fixture::new();
    let _p = f.publication();
    let mut j = read_journal(&f.entry, f.uid).unwrap();
    j.result = Some(ResultBinding {
        path: f.result_path(),
        sha256: "a".repeat(64),
    });
    save(&f.entry, &j, f.uid, f.gid).unwrap();
    let result = f.result();
    atomic_json(&f.result_path(), &result, f.uid, f.gid).unwrap();
    let raw = fs::read(f.result_path()).unwrap();
    assert_eq!(
        recover(&f.entry, f.uid, f.gid).unwrap_err(),
        "cache_result_conflict"
    );
    assert_eq!(fs::read(f.result_path()).unwrap(), raw);
    assert_eq!(fs::read(f.entry.join("current.json")).unwrap(), f.old);
    assert!(f.entry.join(JOURNAL).exists());
}
#[test]
fn successful_publication_requires_cleanup_and_commits_actual_receipt_and_pointer() {
    let f = Fixture::new();
    let p = f.publication();
    p.finish(
        &f.result_path(),
        &f.result(),
        f.gid,
        &AtomicBool::new(false),
        &f.root.join("cancelled"),
    )
    .unwrap();
    let pointer: Pointer =
        strict(&read_owned(&f.entry.join("current.json"), f.uid, 16384).unwrap()).unwrap();
    assert_eq!(pointer, f.pointer);
    let result: Value = strict(&read_owned(&f.result_path(), f.uid, 10000).unwrap()).unwrap();
    assert_eq!(result, f.result());
    assert!(!f.entry.join(JOURNAL).exists());
}
#[test]
fn cancelled_commit_cannot_publish_pass_and_committed_uncertainty_preserves_history() {
    let f = Fixture::new();
    let p = f.publication();
    assert_eq!(
        p.finish(
            &f.result_path(),
            &f.result(),
            f.gid,
            &AtomicBool::new(true),
            &f.root.join("cancelled")
        )
        .unwrap_err(),
        "cache_commit_cancelled"
    );
    assert!(!f.result_path().exists());
    assert_eq!(fs::read(f.entry.join("current.json")).unwrap(), f.old);
    let f = Fixture::new();
    let _p = f.publication();
    let mut j = read_journal(&f.entry, f.uid).unwrap();
    j.result = Some(ResultBinding {
        path: f.result_path(),
        sha256: "b".repeat(64),
    });
    j.committed = true;
    save(&f.entry, &j, f.uid, f.gid).unwrap();
    let before = fs::read(f.entry.join(JOURNAL)).unwrap();
    assert_eq!(
        recover(&f.entry, f.uid, f.gid).unwrap_err(),
        "committed_cache_result_unavailable"
    );
    assert_eq!(fs::read(f.entry.join(JOURNAL)).unwrap(), before);
    assert_eq!(fs::read(f.entry.join("current.json")).unwrap(), f.old);
}
