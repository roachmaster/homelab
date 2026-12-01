use forge_clients::fifo::*;
use forge_clients::process::boot::memory::MemoryProcessClient;
use forge_clients::process::{ProcessError, TimeoutPolicy};
use std::path::PathBuf;
use std::time::Duration;

#[test]
fn builds_exact_mkfifo_argv_with_and_without_mode() {
    let mem = MemoryProcessClient::new();
    mem.push_exit(0, b"", b"");
    mem.push_exit(0, b"", b"");
    let client = FifoClient::with_default_policy(mem.clone());
    let timeout = TimeoutPolicy::Bounded(Duration::from_secs(5));

    client
        .create(
            &FifoCreateOptions {
                path: PathBuf::from("/tmp/forge.pipe"),
                mode: Some(0o600),
            },
            timeout,
        )
        .unwrap();
    client
        .create(
            &FifoCreateOptions {
                path: PathBuf::from("/tmp/default.pipe"),
                mode: None,
            },
            timeout,
        )
        .unwrap();

    let reqs = mem.recorded_requests();
    assert_eq!(reqs.len(), 2);
    assert_eq!(
        reqs[0].argv,
        vec!["mkfifo", "-m", "0600", "--", "/tmp/forge.pipe"]
    );
    assert_eq!(reqs[1].argv, vec!["mkfifo", "--", "/tmp/default.pipe"]);
}

#[test]
fn rejects_empty_path_or_out_of_range_mode_purely() {
    let mem = MemoryProcessClient::new();
    let client = FifoClient::with_default_policy(mem.clone());
    let timeout = TimeoutPolicy::Bounded(Duration::from_secs(5));

    assert!(matches!(
        client.create(&FifoCreateOptions::default(), timeout),
        Err(ProcessError::InvalidRequest(_))
    ));
    assert!(matches!(
        client.create(
            &FifoCreateOptions {
                path: PathBuf::from("/tmp/p"),
                mode: Some(0o10000),
            },
            timeout,
        ),
        Err(ProcessError::InvalidRequest(_))
    ));
    assert!(mem.recorded_requests().is_empty());
}
