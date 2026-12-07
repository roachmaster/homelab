//! Filesystem identity and exclusive writer regressions on an owned checkout.
use super::{WriterFence, WriterIdentity};
use crate::worker::workspace_sync::{Assignment, SyncScope};
use std::{fs, os::unix::fs::symlink, path::PathBuf};
use uuid::Uuid;

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!("forge-index-{}", Uuid::new_v4()));
        fs::create_dir_all(root.join("repo/.git")).unwrap();
        fs::create_dir(root.join("evidence")).unwrap();
        Self(root)
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn identity(generation: i64) -> WriterIdentity {
    WriterIdentity {
        lease: Uuid::new_v4(),
        job_uid: Uuid::new_v4(),
        pod_uid: Uuid::new_v4(),
        generation,
    }
}
fn assignment() -> Assignment {
    Assignment {
        scope: SyncScope {
            owner: "mission-control".into(),
            project: "homelab".into(),
            agent: "grok".into(),
        },
        branch: "feature/grok".into(),
        namespace: "cicd".into(),
        claim: "forge-grok-proxy-smoke-workspace".into(),
    }
}

#[test]
fn second_live_writer_and_older_generation_cannot_enter() {
    let f = Fixture::new();
    let root = f.0.join("evidence");
    let repo = f.0.join("repo");
    let first = WriterFence::acquire(&root).unwrap();
    assert!(WriterFence::acquire(&root).is_err());
    let assignment = assignment();
    let writer = identity(13);
    first.admit(&assignment, &writer).unwrap();
    first
        .begin(&repo, &assignment, &writer, None, None)
        .unwrap();
    drop(first);
    let successor = WriterFence::acquire(&root).unwrap();
    assert!(successor.admit(&assignment, &identity(12)).is_err());
    assert!(successor.admit(&assignment, &identity(13)).is_err());
    let mut foreign = assignment.clone();
    foreign.scope.owner = "another".into();
    assert!(successor.admit(&foreign, &identity(14)).is_err());
}
#[test]
fn inherited_lock_is_preserved_without_a_matching_preoperation_marker() {
    let f = Fixture::new();
    let git = f.0.join("repo/.git");
    let lock = git.join("index.lock");
    fs::write(&lock, b"already present").unwrap();
    let fence = WriterFence::acquire(&f.0.join("evidence")).unwrap();
    let previous = identity(1);
    let next = identity(2);
    let scope = assignment();
    assert!(fence
        .begin(&f.0.join("repo"), &scope, &previous, None, None)
        .is_err());
    assert!(fence
        .begin(&f.0.join("repo"), &scope, &next, Some(&previous), None)
        .is_err());
    assert_eq!(fs::read(lock).unwrap(), b"already present");
}
#[test]
fn confirmed_predecessor_cannot_unlink_aliased_files_or_a_replaced_git_directory() {
    let f = Fixture::new();
    let repo = f.0.join("repo");
    let git = repo.join(".git");
    let lock = git.join("index.lock");
    let outside = f.0.join("sentinel");
    fs::write(&outside, b"preserve").unwrap();
    let fence = WriterFence::acquire(&f.0.join("evidence")).unwrap();
    let prior = identity(8);
    let next = identity(9);
    let scope = assignment();
    fence.begin(&repo, &scope, &prior, None, None).unwrap();
    symlink(&outside, &lock).unwrap();
    assert!(fence
        .begin(&repo, &scope, &next, Some(&prior), None)
        .is_err());
    assert!(lock.is_symlink());
    fs::remove_file(&lock).unwrap();
    fs::hard_link(&outside, &lock).unwrap();
    assert!(fence
        .begin(&repo, &scope, &next, Some(&prior), None)
        .is_err());
    fs::remove_file(&lock).unwrap();
    fs::rename(&git, repo.join("original.git")).unwrap();
    fs::create_dir(&git).unwrap();
    fs::write(&lock, b"new checkout").unwrap();
    assert!(fence
        .begin(&repo, &scope, &next, Some(&prior), None)
        .is_err());
    assert_eq!(fs::read(lock).unwrap(), b"new checkout");
    assert_eq!(fs::read(outside).unwrap(), b"preserve");
}

#[test]
fn cancellation_fencing_applies_across_all_four_writer_roles() {
    use super::WriterRole;
    let f = Fixture::new();
    let root = f.0.join("evidence");
    let repo = f.0.join("repo");
    let scope = assignment();

    for (gen, role) in [
        (1, WriterRole::Task),
        (2, WriterRole::Sync),
        (3, WriterRole::Repair),
        (4, WriterRole::Coverage),
    ] {
        let fence = WriterFence::acquire(&root).unwrap();
        let w = identity(gen);
        fence.admit_role(&scope, role, &w).unwrap();
        fence.begin(&repo, &scope, &w, None, None).unwrap();
        // Prior generation rejected for every role after handover
        assert!(fence.admit_role(&scope, role, &identity(gen - 1)).is_err());
    }
}
