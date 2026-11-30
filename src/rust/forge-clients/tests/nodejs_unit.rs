use forge_clients::nodejs::*;
use forge_clients::process::boot::memory::MemoryProcessClient;
use forge_clients::process::{ProcessError, TimeoutPolicy};
use std::path::PathBuf;
use std::time::Duration;

#[test]
fn builds_exact_argv_for_version_script_and_npx() {
    let mem = MemoryProcessClient::new();
    mem.push_exit(0, b"v22.1.0\n", b"");
    mem.push_exit(0, b"script-ok\n", b"");
    mem.push_exit(0, b"npx-ok\n", b"");
    let client = NodeJsClient::with_default_policy(mem.clone());
    let timeout = TimeoutPolicy::Bounded(Duration::from_secs(20));

    client.version(timeout).unwrap();
    client
        .run_script(
            &NodeScriptOptions {
                script: PathBuf::from("tests/browser/journey.mjs"),
                cwd: Some(PathBuf::from("/workspace")),
                node_args: vec!["--enable-source-maps".into()],
                args: vec!["--headless".into(), "true".into()],
            },
            timeout,
        )
        .unwrap();
    client
        .npx_run(
            &NpxOptions {
                package_command: "playwright".into(),
                cwd: Some(PathBuf::from("/workspace")),
                yes: true,
                no_install: false,
                args: vec!["--version".into()],
            },
            timeout,
        )
        .unwrap();

    let reqs = mem.recorded_requests();
    assert_eq!(reqs.len(), 3);
    assert_eq!(reqs[0].argv, vec!["node", "--version"]);
    assert_eq!(
        reqs[1].argv,
        vec![
            "node",
            "--enable-source-maps",
            "tests/browser/journey.mjs",
            "--headless",
            "true",
        ]
    );
    assert_eq!(reqs[1].cwd, Some(PathBuf::from("/workspace")));
    assert_eq!(
        reqs[2].argv,
        vec!["npx", "--yes", "playwright", "--version"]
    );
    assert_eq!(reqs[2].cwd, Some(PathBuf::from("/workspace")));
}

#[test]
fn rejects_empty_script_and_conflicting_npx_flags_purely() {
    let mem = MemoryProcessClient::new();
    let client = NodeJsClient::with_default_policy(mem.clone());
    let timeout = TimeoutPolicy::Bounded(Duration::from_secs(5));

    assert!(matches!(
        client.run_script(&NodeScriptOptions::default(), timeout),
        Err(ProcessError::InvalidRequest(_))
    ));
    assert!(matches!(
        client.npx_run(
            &NpxOptions {
                package_command: "eslint".into(),
                yes: true,
                no_install: true,
                ..NpxOptions::default()
            },
            timeout,
        ),
        Err(ProcessError::InvalidRequest(_))
    ));
    assert!(mem.recorded_requests().is_empty());
}
