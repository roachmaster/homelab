use crate::git::{
    GitClient, GitError, GitPolicy, DEFAULT_GIT_MAX_STDERR, DEFAULT_GIT_MAX_STDOUT,
    MAX_WORKSPACE_BUNDLE_BYTES,
};
use crate::process::boot::memory::MemoryProcessClient;
use crate::process::{
    EnvPolicy, ExitStatus, ProcessError, ProcessResponse, StdinPolicy, StdioPolicy,
    TeardownPolicy, TimeoutPolicy,
};
use std::path::{Path, PathBuf};
use std::time::Duration;

#[test]
fn build_request_pins_studio_git_hygiene_and_bounds() {
    let double = MemoryProcessClient::new();
    let git = GitClient::new(double, GitPolicy::default().with_no_optional_locks(true));
    let req = git.build_request(Path::new("/repo"), &["rev-parse", "HEAD"], None);

    assert_eq!(
        req.argv,
        vec![
            "/usr/bin/git",
            "--no-optional-locks",
            "-C",
            "/repo",
            "rev-parse",
            "HEAD",
        ]
    );
    assert_eq!(req.cwd, None);
    assert_eq!(req.stdin, StdinPolicy::Null);
    assert_eq!(
        req.stdio,
        StdioPolicy::Capture {
            max_stdout: Some(16 * 1024 * 1024),
            max_stderr: Some(1024 * 1024),
            discard_stderr: false,
        }
    );
    assert_eq!(req.timeout, TimeoutPolicy::Bounded(Duration::from_secs(40)));
    assert_eq!(
        req.teardown,
        TeardownPolicy::ProcessGroup {
            grace: Duration::from_secs(2),
            kill_wait: Duration::from_secs(2),
        }
    );
    assert_eq!(req.credentials, None);
    match req.env {
        EnvPolicy::Cleared { retain, set } => {
            assert!(retain.is_empty());
            assert_eq!(set.get("PATH").map(String::as_str), Some("/usr/bin"));
            assert_eq!(set.get("LANG").map(String::as_str), Some("C"));
            assert_eq!(
                set.get("GIT_CONFIG_NOSYSTEM").map(String::as_str),
                Some("1")
            );
            assert_eq!(
                set.get("GIT_CONFIG_GLOBAL").map(String::as_str),
                Some("/dev/null")
            );
            assert_eq!(
                set.get("GIT_TERMINAL_PROMPT").map(String::as_str),
                Some("0")
            );
        }
        other => panic!("expected cleared env, got {other:?}"),
    }
}

#[test]
fn maps_success_nonzero_truncation_timeout_and_unconfirmed_cleanup() {
    let double = MemoryProcessClient::new();
    double.push_exit(0, b"deadbeef\n", b"");
    double.push_exit(128, b"", b"fatal: not a git repository\n");
    double.push_truncated(
        ExitStatus::Exited(0),
        b"cut".to_vec(),
        Vec::new(),
        true,
        false,
    );
    double.push_truncated(
        ExitStatus::Exited(0),
        Vec::new(),
        b"cut".to_vec(),
        false,
        true,
    );
    double.push_timeout(Duration::from_secs(5), true);
    double.push_timeout(Duration::from_secs(5), false);
    double.push_response(ProcessResponse {
        status: ExitStatus::Exited(0),
        stdout: Vec::new(),
        stderr: Vec::new(),
        timed_out: false,
        stdout_truncated: false,
        stderr_truncated: false,
        cleanup_confirmed: false,
    });

    let git = GitClient::with_default_policy(double.clone());
    let repo = Path::new("/repo");

    assert_eq!(
        git.run_bytes(repo, &["rev-parse", "HEAD"]).unwrap(),
        b"deadbeef\n"
    );

    let nz = git.run_bytes(repo, &["status"]).unwrap_err();
    assert!(matches!(
        nz,
        GitError::NonZero {
            status: ExitStatus::Exited(128),
            ..
        }
    ));

    assert_eq!(
        git.run_bytes(repo, &["archive", "HEAD"]).unwrap_err(),
        GitError::Truncated { stream: "stdout" }
    );
    assert_eq!(
        git.run_bytes(repo, &["log"]).unwrap_err(),
        GitError::Truncated { stream: "stderr" }
    );

    let timed_ok = git
        .run_bytes_with_timeout(repo, &["fsck"], Duration::from_secs(5))
        .unwrap_err();
    assert!(matches!(
        timed_ok,
        GitError::Process(ProcessError::TimedOut {
            cleanup_confirmed: true,
            ..
        })
    ));

    assert_eq!(
        git.run_bytes_with_timeout(repo, &["fsck"], Duration::from_secs(5))
            .unwrap_err(),
        GitError::CleanupUnconfirmed
    );
    assert_eq!(
        git.run_bytes(repo, &["status"]).unwrap_err(),
        GitError::CleanupUnconfirmed
    );

    // Zero timeout is rejected purely before popping any response.
    assert!(matches!(
        git.run_bytes_with_timeout(repo, &["status"], Duration::ZERO),
        Err(GitError::Process(ProcessError::InvalidRequest(_)))
    ));
    assert_eq!(double.recorded_requests().len(), 7);
}

#[test]
fn only_the_workspace_reader_uses_the_protected_credential_home() {
    for enabled in [false, true] {
        let git = GitClient::new(
            MemoryProcessClient::new(),
            GitPolicy {
                workspace_reader: enabled,
                ..Default::default()
            },
        );
        let req = git.build_request(Path::new("/workspace/homelab"), &["fetch", "origin"], None);
        let EnvPolicy::Cleared { retain, set } = req.env else {
            panic!("git must clear inherited credentials")
        };
        assert!(retain.is_empty());
        assert_eq!(
            set.get("HOME").map(String::as_str),
            enabled.then_some("/home/forge")
        );
        assert_eq!(set.get("GIT_CONFIG_GLOBAL").unwrap(), "/dev/null");
        assert_eq!(set.get("GIT_TERMINAL_PROMPT").unwrap(), "0");
    }
}

#[test]
fn trusted_directory_is_emitted_as_scoped_env_config() {
    for trusted in [None, Some(PathBuf::from("/workspace/homelab"))] {
        let git = GitClient::new(
            MemoryProcessClient::new(),
            GitPolicy {
                trusted_directory: trusted.clone(),
                ..Default::default()
            },
        );
        let req = git.build_request(Path::new("/workspace/homelab"), &["status"], None);
        let EnvPolicy::Cleared { set, .. } = req.env else {
            panic!("git must clear inherited credentials")
        };
        match &trusted {
            None => {
                assert!(!set.contains_key("GIT_CONFIG_COUNT"));
                assert!(!set.contains_key("GIT_CONFIG_KEY_0"));
                assert!(!set.contains_key("GIT_CONFIG_VALUE_0"));
            }
            Some(dir) => {
                assert_eq!(set.get("GIT_CONFIG_COUNT").unwrap(), "1");
                assert_eq!(set.get("GIT_CONFIG_KEY_0").unwrap(), "safe.directory");
                assert_eq!(
                    set.get("GIT_CONFIG_VALUE_0").unwrap(),
                    &dir.to_string_lossy().into_owned()
                );
            }
        }
        // The pinned hygiene is unchanged either way.
        assert_eq!(set.get("GIT_CONFIG_NOSYSTEM").unwrap(), "1");
        assert_eq!(set.get("GIT_CONFIG_GLOBAL").unwrap(), "/dev/null");
    }
}

#[test]
fn workspace_bundle_admits_one_feature_ref_and_refuses_truncated_output() {
    let io = MemoryProcessClient::new();
    let git = GitClient::with_default_policy(io.clone());
    for invalid in [
        "main",
        "feature/*",
        "feature/a..b",
        "feature/codex\nfeature/grok",
        "",
    ] {
        assert!(git.workspace_bundle(Path::new("/repo"), invalid).is_err());
    }
    assert!(io.recorded_requests().is_empty());
    io.push_truncated(
        ExitStatus::Exited(0),
        b"partial pack".to_vec(),
        Vec::new(),
        true,
        false,
    );
    assert!(matches!(
        git.workspace_bundle(Path::new("/repo"), "feature/codex"),
        Err(GitError::Truncated { stream: "stdout" })
    ));
    let requests = io.recorded_requests();
    assert_eq!(requests.len(), 1);
    assert!(requests[0].argv.ends_with(
        &[
            "bundle",
            "create",
            "--version=2",
            "-",
            "refs/heads/feature/codex"
        ]
        .map(String::from)
    ));
    assert_eq!(
        requests[0].stdio,
        StdioPolicy::Capture {
            max_stdout: Some(MAX_WORKSPACE_BUNDLE_BYTES),
            max_stderr: Some(DEFAULT_GIT_MAX_STDERR),
            discard_stderr: false
        }
    );
    assert_eq!(git.policy().max_stdout, Some(DEFAULT_GIT_MAX_STDOUT));
}
