use forge_clients::process::boot::memory::MemoryProcessClient;
use forge_clients::process::{ProcessError, TimeoutPolicy};
use forge_clients::uname::{UnameClient, UnameQueryOptions};
use std::time::Duration;

#[test]
fn builds_exact_uname_argv() {
    let mem = MemoryProcessClient::new();
    mem.push_exit(0, b"Linux 6.8.0 x86_64\n", b"");
    mem.push_exit(0, b"all\n", b"");
    let client = UnameClient::with_default_policy(mem.clone());
    let timeout = TimeoutPolicy::Bounded(Duration::from_secs(5));

    let text = client
        .query(
            UnameQueryOptions {
                kernel_name: true,
                kernel_release: true,
                machine: true,
                all: false,
            },
            timeout,
        )
        .unwrap();
    assert_eq!(text.stdout, "Linux 6.8.0 x86_64\n");

    client
        .query(
            UnameQueryOptions {
                all: true,
                ..UnameQueryOptions::default()
            },
            timeout,
        )
        .unwrap();

    let reqs = mem.recorded_requests();
    assert_eq!(reqs.len(), 2);
    assert_eq!(reqs[0].argv, vec!["uname", "-s", "-r", "-m"]);
    assert_eq!(reqs[1].argv, vec!["uname", "-a"]);
}

#[test]
fn rejects_empty_query_flags_purely() {
    let mem = MemoryProcessClient::new();
    let client = UnameClient::with_default_policy(mem.clone());
    let timeout = TimeoutPolicy::Bounded(Duration::from_secs(5));

    assert!(matches!(
        client.query(UnameQueryOptions::default(), timeout),
        Err(ProcessError::InvalidRequest(_))
    ));
    assert!(mem.recorded_requests().is_empty());
}
