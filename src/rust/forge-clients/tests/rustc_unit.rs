use forge_clients::process::boot::memory::MemoryProcessClient;
use forge_clients::process::{ProcessError, TimeoutPolicy};
use forge_clients::rustc::*;
use std::path::PathBuf;
use std::time::Duration;

#[test]
fn builds_exact_rustc_argv_for_compile_version_and_verbose_version() {
    let mem = MemoryProcessClient::new();
    mem.push_exit(0, b"", b"");
    mem.push_exit(0, b"rustc 1.97.1\n", b"");
    mem.push_exit(0, b"rustc 1.97.1\nhost: aarch64\n", b"");
    let client = RustcClient::with_default_policy(mem.clone());
    let timeout = TimeoutPolicy::Bounded(Duration::from_secs(30));

    client
        .compile(
            &RustcCompileOptions {
                source: PathBuf::from("src/main.rs"),
                cwd: Some(PathBuf::from("/workspace/probe")),
                edition: Some(RustEdition::Edition2024),
                crate_type: Some(RustCrateType::Bin),
                opt_level: Some(RustOptLevel::Two),
                emit: vec![RustEmitKind::Link, RustEmitKind::DepInfo],
                output_path: Some(PathBuf::from("target/probe")),
                extra_args: vec!["--deny".into(), "warnings".into()],
            },
            timeout,
        )
        .unwrap();
    client.version(timeout).unwrap();
    client.version_verbose(timeout).unwrap();

    let reqs = mem.recorded_requests();
    assert_eq!(reqs.len(), 3);
    assert_eq!(
        reqs[0].argv,
        vec![
            "rustc",
            "--edition",
            "2024",
            "--crate-type",
            "bin",
            "-C",
            "opt-level=2",
            "--emit",
            "link,dep-info",
            "-o",
            "target/probe",
            "src/main.rs",
            "--deny",
            "warnings",
        ]
    );
    assert_eq!(reqs[0].cwd, Some(PathBuf::from("/workspace/probe")));
    assert_eq!(reqs[1].argv, vec!["rustc", "--version"]);
    assert_eq!(reqs[2].argv, vec!["rustc", "-Vv"]);
}

#[test]
fn rejects_empty_source_or_output_path_purely() {
    let mem = MemoryProcessClient::new();
    let client = RustcClient::with_default_policy(mem.clone());
    let timeout = TimeoutPolicy::Bounded(Duration::from_secs(5));

    assert!(matches!(
        client.compile(&RustcCompileOptions::default(), timeout),
        Err(ProcessError::InvalidRequest(_))
    ));
    assert!(matches!(
        client.compile(
            &RustcCompileOptions {
                source: PathBuf::from("lib.rs"),
                output_path: Some(PathBuf::new()),
                ..RustcCompileOptions::default()
            },
            timeout,
        ),
        Err(ProcessError::InvalidRequest(_))
    ));
    assert!(mem.recorded_requests().is_empty());
}
