use forge_clients::process::boot::memory::MemoryProcessClient;
use forge_clients::process::{ProcessError, TimeoutPolicy};
use forge_clients::python::*;
use std::path::PathBuf;
use std::time::Duration;

#[test]
fn builds_exact_python_argv_for_version_script_and_module() {
    let mem = MemoryProcessClient::new();
    mem.push_exit(0, b"Python 3.12.3\n", b"");
    mem.push_exit(0, b"script-out\n", b"");
    mem.push_exit(0, b"mod-out\n", b"");
    let client = PythonClient::with_default_policy(mem.clone());
    let timeout = TimeoutPolicy::Bounded(Duration::from_secs(15));

    client.version(timeout).unwrap();
    client
        .run_script(
            &PythonScriptOptions {
                script: PathBuf::from("scripts/check.py"),
                cwd: Some(PathBuf::from("/workspace")),
                unbuffered: true,
                args: vec!["--strict".into(), "all".into()],
            },
            timeout,
        )
        .unwrap();
    client
        .run_module(
            &PythonModuleOptions {
                module: "http.server".into(),
                cwd: Some(PathBuf::from("/srv")),
                unbuffered: false,
                args: vec!["8080".into()],
            },
            timeout,
        )
        .unwrap();

    let reqs = mem.recorded_requests();
    assert_eq!(reqs.len(), 3);
    assert_eq!(reqs[0].argv, vec!["python3", "--version"]);
    assert_eq!(
        reqs[1].argv,
        vec!["python3", "-u", "scripts/check.py", "--strict", "all"]
    );
    assert_eq!(reqs[1].cwd, Some(PathBuf::from("/workspace")));
    assert_eq!(reqs[2].argv, vec!["python3", "-m", "http.server", "8080"]);
    assert_eq!(reqs[2].cwd, Some(PathBuf::from("/srv")));
}

#[test]
fn rejects_empty_script_and_flag_like_module_purely() {
    let mem = MemoryProcessClient::new();
    let client = PythonClient::with_default_policy(mem.clone());
    let timeout = TimeoutPolicy::Bounded(Duration::from_secs(5));

    assert!(matches!(
        client.run_script(&PythonScriptOptions::default(), timeout),
        Err(ProcessError::InvalidRequest(_))
    ));
    assert!(matches!(
        client.run_module(
            &PythonModuleOptions {
                module: "-c".into(),
                ..PythonModuleOptions::default()
            },
            timeout,
        ),
        Err(ProcessError::InvalidRequest(_))
    ));
    assert!(mem.recorded_requests().is_empty());
}
