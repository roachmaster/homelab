use forge_clients::make::*;
use forge_clients::process::boot::memory::MemoryProcessClient;
use forge_clients::process::{ExitStatus, ProcessError, TimeoutPolicy};
use std::path::PathBuf;
use std::time::Duration;

#[test]
fn builds_exact_make_argv_with_directory_dry_run_targets_vars_and_tail() {
    let mem = MemoryProcessClient::new();
    mem.push_exit(0, b"built\n", b"");
    let client = MakeClient::with_default_policy(mem.clone());
    let timeout = TimeoutPolicy::Bounded(Duration::from_secs(90));

    let opts = MakeRunOptions {
        targets: vec!["ci".into(), "ui-qa".into()],
        vars: vec![
            MakeVar::new("CARGO_TARGET_DIR", "/tmp/target"),
            MakeVar::new("V", "1"),
        ],
        working_dir: Some(PathBuf::from("/workspace/homelab")),
        dry_run: true,
        extra_args: vec!["--keep-going".into()],
    };

    let resp = client.run(&opts, timeout).unwrap();
    assert_eq!(resp.status, ExitStatus::Exited(0));
    let reqs = mem.recorded_requests();
    assert_eq!(reqs.len(), 1);
    assert_eq!(
        reqs[0].argv,
        vec![
            "make",
            "-C",
            "/workspace/homelab",
            "-n",
            "ci",
            "ui-qa",
            "CARGO_TARGET_DIR=/tmp/target",
            "V=1",
            "--keep-going",
        ]
    );
    assert_eq!(reqs[0].cwd, None);
    assert_eq!(reqs[0].timeout, timeout);
}

#[test]
fn rejects_missing_targets_or_invalid_var_name_purely() {
    let mem = MemoryProcessClient::new();
    let client = MakeClient::with_default_policy(mem.clone());
    let timeout = TimeoutPolicy::Bounded(Duration::from_secs(5));

    assert!(matches!(
        client.run(&MakeRunOptions::default(), timeout),
        Err(ProcessError::InvalidRequest(_))
    ));

    let bad_var = MakeRunOptions {
        targets: vec!["test".into()],
        vars: vec![MakeVar::new("BAD=KEY", "1")],
        ..MakeRunOptions::default()
    };
    assert!(matches!(
        client.run(&bad_var, timeout),
        Err(ProcessError::InvalidRequest(_))
    ));
    assert!(mem.recorded_requests().is_empty());
}
