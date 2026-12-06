use super::*;
use forge_usage::rpc::SpawnSpec;

#[test]
fn std_factory_runs_true_and_reports_exit() {
    #[cfg(target_os = "linux")]
    let true_bin = "/bin/true";
    #[cfg(not(target_os = "linux"))]
    let true_bin = "/usr/bin/true";
    let factory = StdProcessFactory;
    let mut process = factory
        .spawn(&SpawnSpec {
            argv: vec![true_bin.to_string()],
            env: Vec::new(),
            run_uid: None,
            run_gid: None,
            piped_stdin: true,
        })
        .unwrap();
    assert_eq!(process.wait(Duration::from_secs(5)).unwrap(), 0);
}

#[test]
fn std_factory_captures_stdout_events() {
    let factory = StdProcessFactory;
    let mut process = factory
        .spawn(&SpawnSpec {
            argv: vec!["/bin/echo".to_string(), "codex-cli 1.2.3".to_string()],
            env: Vec::new(),
            run_uid: None,
            run_gid: None,
            piped_stdin: true,
        })
        .unwrap();
    let mut text = Vec::new();
    loop {
        match process.next_event(Duration::from_secs(5)) {
            Some((StreamKind::Stdout, StreamEvent::Chunk(chunk))) => text.extend(chunk),
            Some((StreamKind::Stdout, StreamEvent::Eof)) => break,
            Some(_) => continue,
            None => break,
        }
    }
    assert_eq!(String::from_utf8(text).unwrap(), "codex-cli 1.2.3\n");
}
