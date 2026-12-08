use super::super::prepare::{check_clean, classify_prepare_failure, validate_tree};
use crate::verifier::{ExecutionRequest, ExecutionResult, ProcessAuthority};
use forge_core::io_client::IoClient;
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Instant;
fn row(mode: &str, kind: &str, path: &str) -> Vec<u8> {
    format!("{mode} {kind} {} 1\t{path}\0", "a".repeat(40)).into_bytes()
}
#[test]
fn complete_tree_admission_rejects_unsafe_entries_without_blanket_fixture_exclusions() {
    assert_eq!(
        validate_tree(&row("100644", "blob", "src/main.rs")).unwrap(),
        ["src/main.rs"]
    );
    for bad in [
        row("120000", "blob", "link"),
        row("160000", "commit", "submodule"),
        row("100644", "blob", "../escape"),
        row("100644", "blob", ".git/config"),
        row("100644", "blob", ".GIT/config"),
        row("100644", "blob", "/absolute"),
        row("100644", "blob", "control\nname"),
    ] {
        assert!(validate_tree(&bad).is_err());
    }
    assert!(validate_tree(&row("100644", "blob", "fixtures/target/expected.json")).is_ok());
    assert!(validate_tree(&row("100644", "blob", "fixtures/node_modules/package.json")).is_ok());
    let mut duplicate = row("100644", "blob", "source");
    duplicate.extend(row("100755", "blob", "source"));
    assert!(validate_tree(&duplicate).is_err());
    let depth = (0..66).map(|_| "a").collect::<Vec<_>>().join("/");
    assert!(validate_tree(&row("100644", "blob", &depth)).is_err());
}
#[test]
fn preparation_classifications_are_closed_and_preserve_all_five_reference_reasons() {
    for (input, expected) in [
        ("native_policy_pin_mismatch", "gate_manifest_mismatch"),
        ("child_digest_mismatch", "verifier_digest_mismatch"),
        ("source_bound", "source_bounds_exceeded"),
        ("file_unavailable", "io_unavailable"),
        ("git_observation_failed", "checkout_failed"),
    ] {
        assert_eq!(classify_prepare_failure(input), expected);
    }
}

struct CapturedRequest {
    argv: Vec<String>,
    cwd: Option<std::path::PathBuf>,
    env: BTreeMap<String, String>,
    deadline: Instant,
    max_output: usize,
    cancellation: Arc<AtomicBool>,
    cancellation_file: Option<std::path::PathBuf>,
    has_log: bool,
    authority: ProcessAuthority,
}

struct StrictProcessPort {
    responses: std::sync::Mutex<std::collections::VecDeque<Result<ExecutionResult, String>>>,
    requests: std::sync::Mutex<Vec<CapturedRequest>>,
}

impl StrictProcessPort {
    fn with_response(response: Result<ExecutionResult, String>) -> Self {
        Self {
            responses: std::sync::Mutex::new(std::collections::VecDeque::from([response])),
            requests: std::sync::Mutex::new(Vec::new()),
        }
    }

    fn take_single_request(&self) -> CapturedRequest {
        assert!(
            self.responses.lock().unwrap().is_empty(),
            "scripted IoClient response was not consumed"
        );
        let mut requests = self.requests.lock().unwrap();
        assert_eq!(
            requests.len(),
            1,
            "expected exactly one IoClient::execute call"
        );
        requests.pop().unwrap()
    }
}

impl IoClient for StrictProcessPort {
    type Request = ExecutionRequest;
    type Response = ExecutionResult;
    type Error = String;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        self.requests.lock().unwrap().push(CapturedRequest {
            argv: request.argv,
            cwd: request.cwd,
            env: request.env,
            deadline: request.deadline,
            max_output: request.max_output,
            cancellation: request.cancellation,
            cancellation_file: request.cancellation_file,
            has_log: request.log.is_some(),
            authority: request.authority,
        });
        self.responses
            .lock()
            .unwrap()
            .pop_front()
            .expect("unexpected extra IoClient::execute call")
    }
}

fn assert_git_status_isolation(
    req: &CapturedRequest,
    source: &Path,
    cancellation: &Arc<AtomicBool>,
) {
    assert_eq!(
        req.argv,
        [
            "/usr/bin/git",
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "core.fsmonitor=false",
            "-C",
            source.to_str().unwrap(),
            "status",
            "--porcelain",
            "--untracked-files=no",
        ]
    );
    assert_eq!(req.cwd, None);
    let expected_env: BTreeMap<String, String> = [
        ("PATH", "/usr/bin:/bin"),
        ("HOME", "/nonexistent"),
        ("GIT_CONFIG_NOSYSTEM", "1"),
        ("GIT_CONFIG_GLOBAL", "/dev/null"),
        ("GIT_NO_REPLACE_OBJECTS", "1"),
        ("GIT_OPTIONAL_LOCKS", "0"),
    ]
    .into_iter()
    .map(|(k, v)| (k.into(), v.into()))
    .collect();
    assert_eq!(req.env, expected_env);
    assert_eq!(req.max_output, 32 * 1024 * 1024);
    assert!(Arc::ptr_eq(&req.cancellation, cancellation));
    assert_eq!(req.cancellation_file, None);
    assert!(!req.has_log);
    assert_eq!(req.authority, ProcessAuthority::TrustedObservation);
}

#[test]
fn check_clean_accepts_whitespace_output_with_isolated_git_status_request() {
    let source = Path::new("/repo/worktree");

    for (stdout, far_deadline) in [(Vec::new(), false), (b" \t\r\n".to_vec(), true)] {
        let port = StrictProcessPort::with_response(Ok(ExecutionResult {
            code: 0,
            stdout,
            interrupted: false,
        }));
        let cancellation = Arc::new(AtomicBool::new(false));
        let before = Instant::now();
        let deadline = if far_deadline {
            before + std::time::Duration::from_secs(300)
        } else {
            before + std::time::Duration::from_secs(10)
        };

        assert_eq!(
            check_clean(source, &port, deadline, Arc::clone(&cancellation)),
            Ok(())
        );
        let after = Instant::now();

        let req = port.take_single_request();
        assert_git_status_isolation(&req, source, &cancellation);
        if far_deadline {
            assert!(req.deadline <= after + std::time::Duration::from_secs(30));
            assert!(req.deadline < deadline);
        } else {
            assert_eq!(req.deadline, deadline);
        }
    }
}

#[test]
fn check_clean_rejects_tracked_file_status_output() {
    let source = Path::new("/repo/worktree");
    let port = StrictProcessPort::with_response(Ok(ExecutionResult {
        code: 0,
        stdout: b" M src/source.rs\n".to_vec(),
        interrupted: false,
    }));
    let cancellation = Arc::new(AtomicBool::new(false));
    let deadline = Instant::now() + std::time::Duration::from_secs(10);

    assert_eq!(
        check_clean(source, &port, deadline, Arc::clone(&cancellation)),
        Err("source_changed_during_checks".into())
    );

    let req = port.take_single_request();
    assert_git_status_isolation(&req, source, &cancellation);
    assert_eq!(req.deadline, deadline);
}

#[test]
fn check_clean_fails_on_supervisor_timeout_cancellation_and_nonzero_exit() {
    let source = Path::new("/repo/worktree");
    let cases = [
        (Err("timeout".into()), false, "timeout"),
        (
            Ok(ExecutionResult {
                code: 130,
                stdout: Vec::new(),
                interrupted: true,
            }),
            true,
            "cancelled",
        ),
        (
            Ok(ExecutionResult {
                code: 128,
                stdout: Vec::new(),
                interrupted: false,
            }),
            false,
            "git_observation_failed",
        ),
    ];

    for (response, cancelled, expected_error) in cases {
        let port = StrictProcessPort::with_response(response);
        let cancellation = Arc::new(AtomicBool::new(cancelled));
        let deadline = Instant::now() + std::time::Duration::from_secs(10);

        assert_eq!(
            check_clean(source, &port, deadline, Arc::clone(&cancellation)),
            Err(expected_error.into())
        );

        let req = port.take_single_request();
        assert_git_status_isolation(&req, source, &cancellation);
        assert_eq!(req.deadline, deadline);
    }
}
