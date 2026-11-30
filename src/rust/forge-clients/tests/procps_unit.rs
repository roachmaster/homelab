use forge_clients::process::boot::memory::MemoryProcessClient;
use forge_clients::process::{ProcessError, TimeoutPolicy};
use forge_clients::procps::*;
use std::time::Duration;

#[test]
fn builds_exact_pgrep_and_pkill_argv() {
    let mem = MemoryProcessClient::new();
    mem.push_exit(0, b"123\n", b"");
    mem.push_exit(0, b"", b"");
    let client = ProcpsClient::with_default_policy(mem.clone());
    let timeout = TimeoutPolicy::Bounded(Duration::from_secs(10));

    client
        .pgrep(
            &PgrepOptions {
                uid: Some(1001),
                full: false,
                pattern: None,
                extra_args: Vec::new(),
            },
            timeout,
        )
        .unwrap();
    client
        .pkill(
            &PkillOptions {
                signal: Some(ProcpsSignal::Kill),
                uid: Some(1001),
                full: true,
                pattern: Some("forge-worker".into()),
                extra_args: vec!["--exact".into()],
            },
            timeout,
        )
        .unwrap();

    let reqs = mem.recorded_requests();
    assert_eq!(reqs.len(), 2);
    assert_eq!(reqs[0].argv, vec!["pgrep", "-u", "1001"]);
    assert_eq!(
        reqs[1].argv,
        vec![
            "pkill",
            "-KILL",
            "-u",
            "1001",
            "-f",
            "forge-worker",
            "--exact",
        ]
    );
}

#[test]
fn rejects_empty_selector_or_root_pkill_purely() {
    let mem = MemoryProcessClient::new();
    let client = ProcpsClient::with_default_policy(mem.clone());
    let timeout = TimeoutPolicy::Bounded(Duration::from_secs(5));

    assert!(matches!(
        client.pgrep(&PgrepOptions::default(), timeout),
        Err(ProcessError::InvalidRequest(_))
    ));
    assert!(matches!(
        client.pkill(
            &PkillOptions {
                uid: Some(0),
                ..PkillOptions::default()
            },
            timeout,
        ),
        Err(ProcessError::InvalidRequest(_))
    ));
    assert!(mem.recorded_requests().is_empty());
}
