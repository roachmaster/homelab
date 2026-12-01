use forge_clients::cargo::*;
use forge_clients::process::boot::memory::MemoryProcessClient;
use forge_clients::process::{ExitStatus, ProcessError, StdinPolicy, StdioPolicy, TimeoutPolicy};
use forge_clients::tool::{DEFAULT_TOOL_MAX_STDERR, DEFAULT_TOOL_MAX_STDOUT};
use std::path::PathBuf;
use std::time::Duration;

#[test]
fn builds_exact_argv_for_subcommands_fmt_and_metadata() {
    let mem = MemoryProcessClient::new();
    for _ in 0..7 {
        mem.push_exit(0, b"ok\n", b"");
    }
    let client = CargoClient::with_default_policy(mem.clone());
    let timeout = TimeoutPolicy::Bounded(Duration::from_secs(60));

    let opts = CargoOptions {
        cwd: Some(PathBuf::from("/workspace")),
        manifest_path: Some(PathBuf::from("src/rust/Cargo.toml")),
        package: CargoPackageSelection::Packages(vec!["forge-clients".into(), "forge-core".into()]),
        features: CargoFeatures {
            all_features: false,
            no_default_features: true,
            features: vec!["process".into(), "git".into()],
        },
        release: true,
        extra_args: vec!["--locked".into(), "--offline".into()],
    };

    let check_resp = client.check(&opts, timeout).unwrap();
    assert_eq!(check_resp.status, ExitStatus::Exited(0));
    client.build(&opts, timeout).unwrap();
    client.test(&opts, timeout).unwrap();
    client.clippy(&opts, timeout).unwrap();

    let fmt_check = CargoFmtOptions {
        cwd: None,
        manifest_path: Some(PathBuf::from("src/rust/Cargo.toml")),
        package: CargoPackageSelection::Workspace,
        mode: CargoFmtMode::Check,
        extra_args: vec!["--verbose".into()],
    };
    client.fmt(&fmt_check, timeout).unwrap();

    let fmt_apply = CargoFmtOptions {
        mode: CargoFmtMode::Apply,
        ..fmt_check
    };
    client.fmt(&fmt_apply, timeout).unwrap();

    let meta_opts = CargoMetadataOptions {
        cwd: None,
        manifest_path: Some(PathBuf::from("src/rust/Cargo.toml")),
        features: CargoFeatures {
            all_features: true,
            no_default_features: false,
            features: Vec::new(),
        },
        format_version: Some(1),
        no_deps: true,
        extra_args: vec!["--locked".into()],
    };
    client.metadata(&meta_opts, timeout).unwrap();

    let reqs = mem.recorded_requests();
    assert_eq!(reqs.len(), 7);
    assert_eq!(
        reqs[0].argv,
        vec![
            "cargo",
            "check",
            "--manifest-path",
            "src/rust/Cargo.toml",
            "-p",
            "forge-clients",
            "-p",
            "forge-core",
            "--no-default-features",
            "--features",
            "process,git",
            "--release",
            "--locked",
            "--offline",
        ]
    );
    assert_eq!(reqs[0].cwd, Some(PathBuf::from("/workspace")));
    assert_eq!(reqs[0].stdin, StdinPolicy::Null);
    assert_eq!(
        reqs[0].stdio,
        StdioPolicy::Capture {
            max_stdout: Some(DEFAULT_TOOL_MAX_STDOUT),
            max_stderr: Some(DEFAULT_TOOL_MAX_STDERR),
            discard_stderr: false,
        }
    );
    assert_eq!(reqs[0].timeout, timeout);
    assert_eq!(reqs[1].argv[1], "build");
    assert_eq!(reqs[2].argv[1], "test");
    assert_eq!(reqs[3].argv[1], "clippy");

    assert_eq!(
        reqs[4].argv,
        vec![
            "cargo",
            "fmt",
            "--manifest-path",
            "src/rust/Cargo.toml",
            "--all",
            "--check",
            "--verbose",
        ]
    );
    assert_eq!(
        reqs[5].argv,
        vec![
            "cargo",
            "fmt",
            "--manifest-path",
            "src/rust/Cargo.toml",
            "--all",
            "--verbose",
        ]
    );
    assert_eq!(
        reqs[6].argv,
        vec![
            "cargo",
            "metadata",
            "--manifest-path",
            "src/rust/Cargo.toml",
            "--all-features",
            "--format-version",
            "1",
            "--no-deps",
            "--locked",
        ]
    );
}

#[test]
fn rejects_empty_package_list_or_flag_unsafe_feature_without_consuming_queue() {
    let mem = MemoryProcessClient::new();
    let client = CargoClient::with_default_policy(mem.clone());
    let timeout = TimeoutPolicy::Bounded(Duration::from_secs(10));

    let bad_pkgs = CargoOptions {
        package: CargoPackageSelection::Packages(Vec::new()),
        ..CargoOptions::default()
    };
    assert!(matches!(
        client.build(&bad_pkgs, timeout),
        Err(ProcessError::InvalidRequest(_))
    ));

    let bad_feat = CargoOptions {
        features: CargoFeatures {
            features: vec!["--bad".into()],
            ..CargoFeatures::default()
        },
        ..CargoOptions::default()
    };
    assert!(matches!(
        client.check(&bad_feat, timeout),
        Err(ProcessError::InvalidRequest(_))
    ));
    assert!(mem.recorded_requests().is_empty());
}
