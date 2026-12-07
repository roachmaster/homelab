use super::*;
use crate::worker::workspace::WorkspaceLease;
use std::path::PathBuf;

struct NoGit;
impl GitRunner for NoGit {
    fn git(&mut self, _repo: &Path, _args: &[&str]) -> Result<String, WorkerError> {
        Err(WorkerError::execution("failed", "no git in test"))
    }
}

fn temp_workspace(tag: &str) -> (PathBuf, WorkspaceLease) {
    let root = std::env::temp_dir().join(format!(
        "forge-worker-digest-test-{}-{tag}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("sub")).unwrap();
    std::fs::write(root.join("a.txt"), b"hello").unwrap();
    std::fs::write(root.join("sub/b.txt"), b"world").unwrap();
    let lease = WorkspaceLease {
        path: root.clone(),
        repository: root.clone(),
        git_directory: root.join(".git"),
        task_id: "task".to_string(),
        base_revision: "a3ec03b".to_string(),
        source_repository: None,
        execution_branch: None,
    };
    (root, lease)
}

#[test]
fn digest_is_stable_and_content_sensitive() {
    let (root, lease) = temp_workspace("stable");
    let mut git = NoGit;
    let first = lease.digest(&mut git).unwrap();
    assert_eq!(first.len(), 64);
    assert_eq!(first, lease.digest(&mut git).unwrap());
    std::fs::write(root.join("a.txt"), b"changed").unwrap();
    assert_ne!(first, lease.digest(&mut git).unwrap());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn source_digest_skips_root_gitfile() {
    let (root, lease) = temp_workspace("gitfile");
    std::fs::write(root.join(".git"), b"gitdir: elsewhere").unwrap();
    let mut git = NoGit;
    let full = lease.digest(&mut git).unwrap();
    let source = lease.source_digest(&mut git).unwrap();
    assert_ne!(full, source);
    std::fs::remove_file(root.join(".git")).unwrap();
    assert_eq!(source, lease.digest(&mut git).unwrap());
    let _ = std::fs::remove_dir_all(&root);
}
