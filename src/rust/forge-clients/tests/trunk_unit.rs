use forge_clients::process::boot::memory::MemoryProcessClient;
use forge_clients::process::{ProcessError, TimeoutPolicy};
use forge_clients::trunk::*;
use std::path::PathBuf;
use std::time::Duration;

#[test]
fn builds_exact_trunk_argv_for_version_and_build() {
    let mem = MemoryProcessClient::new();
    mem.push_exit(0, b"trunk 0.21.4\n", b"");
    mem.push_exit(0, b"dist ready\n", b"");
    let client = TrunkClient::with_default_policy(mem.clone());
    let timeout = TimeoutPolicy::Bounded(Duration::from_secs(120));

    client.version(timeout).unwrap();
    client
        .build(
            &TrunkBuildOptions {
                cwd: Some(PathBuf::from("/workspace/ui")),
                dist_dir: Some(PathBuf::from("pkg/dist")),
                release: true,
                manifest_path: Some(PathBuf::from("Cargo.toml")),
                extra_args: vec!["--offline".into()],
            },
            timeout,
        )
        .unwrap();

    let reqs = mem.recorded_requests();
    assert_eq!(reqs.len(), 2);
    assert_eq!(reqs[0].argv, vec!["trunk", "--version"]);
    assert_eq!(
        reqs[1].argv,
        vec![
            "trunk",
            "build",
            "--dist",
            "pkg/dist",
            "--release",
            "--manifest-path",
            "Cargo.toml",
            "--offline",
        ]
    );
    assert_eq!(reqs[1].cwd, Some(PathBuf::from("/workspace/ui")));
}

#[test]
fn rejects_empty_dist_dir_purely() {
    let mem = MemoryProcessClient::new();
    let client = TrunkClient::with_default_policy(mem.clone());
    let timeout = TimeoutPolicy::Bounded(Duration::from_secs(5));

    assert!(matches!(
        client.build(
            &TrunkBuildOptions {
                dist_dir: Some(PathBuf::new()),
                ..TrunkBuildOptions::default()
            },
            timeout,
        ),
        Err(ProcessError::InvalidRequest(_))
    ));
    assert!(mem.recorded_requests().is_empty());
}
