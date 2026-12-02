use forge_clients::process::boot::memory::MemoryProcessClient;
use forge_clients::process::{ProcessError, TimeoutPolicy};
use forge_clients::ss::*;
use std::time::Duration;

#[test]
fn builds_exact_ss_argv_with_flags_and_filter() {
    let mem = MemoryProcessClient::new();
    mem.push_exit(0, b"LISTEN 0 128 127.0.0.1:18084 0.0.0.0:*\n", b"");
    let client = SsClient::with_default_policy(mem.clone());
    let timeout = TimeoutPolicy::Bounded(Duration::from_secs(10));

    let out = client
        .list(
            &SsListOptions {
                no_header: true,
                listening: true,
                numeric: true,
                tcp: true,
                udp: false,
                filter: Some("sport = :18084".into()),
                extra_args: Vec::new(),
            },
            timeout,
        )
        .unwrap();
    assert!(out.stdout.contains("127.0.0.1:18084"));

    let reqs = mem.recorded_requests();
    assert_eq!(reqs.len(), 1);
    assert_eq!(
        reqs[0].argv,
        vec!["ss", "-H", "-l", "-n", "-t", "sport = :18084"]
    );
}

#[test]
fn rejects_empty_filter_purely() {
    let mem = MemoryProcessClient::new();
    let client = SsClient::with_default_policy(mem.clone());
    let timeout = TimeoutPolicy::Bounded(Duration::from_secs(5));

    assert!(matches!(
        client.list(
            &SsListOptions {
                filter: Some("   ".into()),
                ..SsListOptions::default()
            },
            timeout,
        ),
        Err(ProcessError::InvalidRequest(_))
    ));
    assert!(mem.recorded_requests().is_empty());
}
