//! Worker role configuration and passfile selection.

use super::*;
use forge_clients::process::boot::memory::MemoryProcessClient;
use forge_clients::process::{EnvPolicy, ExitStatus, StdioPolicy, TeardownPolicy, TimeoutPolicy};

#[test]
fn workspace_git_pins_studio_git_policy_and_maps_outcomes() {
    let double = MemoryProcessClient::new();
    double.push_exit(0, b"blob-bytes", b"");
    double.push_exit(128, b"", b"fatal: bad revision");
    double.push_timeout(Duration::from_secs(40), true);

    let mut git = WorkspaceGit::new(double.clone());
    let ok = git
        .git_bytes(Path::new("/repo"), &["cat-file", "-p", "HEAD"])
        .unwrap();
    assert_eq!(ok, b"blob-bytes");

    let nz = git.git_bytes(Path::new("/repo"), &["status"]).unwrap_err();
    assert!(nz.to_string().contains("exited with"));

    let timed = git.git_bytes(Path::new("/repo"), &["log"]).unwrap_err();
    assert!(timed.to_string().contains("git timed out"));

    let recorded = double.recorded_requests();
    assert_eq!(recorded.len(), 3);
    assert_eq!(
        recorded[0].timeout,
        TimeoutPolicy::Bounded(Duration::from_secs(40))
    );
    assert_eq!(
        recorded[0].teardown,
        TeardownPolicy::ProcessGroup {
            grace: Duration::from_secs(2),
            kill_wait: Duration::from_secs(2),
        }
    );
    assert!(matches!(
        recorded[0].stdio,
        StdioPolicy::Capture {
            max_stdout: Some(16_777_216),
            max_stderr: Some(1_048_576),
            discard_stderr: false,
        }
    ));
    match &recorded[0].env {
        EnvPolicy::Cleared { set, .. } => {
            assert_eq!(set.get("PATH").map(String::as_str), Some("/usr/bin"));
            assert_eq!(
                set.get("GIT_TERMINAL_PROMPT").map(String::as_str),
                Some("0")
            );
        }
        other => panic!("expected cleared env, got {other:?}"),
    }
    let _ = ExitStatus::Exited(0);
}
