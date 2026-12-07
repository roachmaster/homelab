use crate::git::{GitClient, GitOps, GitPolicy};
use crate::process::boot::memory::MemoryProcessClient;
use std::path::Path;
use std::time::Duration;

#[test]
fn fluent_git_repo_builds_byte_identical_request_to_raw_git_client() {
    let double = MemoryProcessClient::new();
    double.push_exit(0, b"abc123\n", b"");

    let policy = GitPolicy::default().with_no_optional_locks(true);
    let client = GitClient::new(double.clone(), policy);
    let ops: &dyn GitOps = &client;

    let repo = Path::new("/tmp/repo");
    let timeout = Duration::from_secs(7);
    let args = &["rev-parse", "HEAD"];

    let expected = client.build_request(repo, args, Some(timeout));
    let built = ops.repo(repo).timeout(timeout).build_request(args);
    assert_eq!(built, expected);

    let out = ops.repo(repo).timeout(timeout).run_bytes(args).unwrap();
    assert_eq!(out, b"abc123\n");
    assert_eq!(double.recorded_requests(), vec![expected]);
}
