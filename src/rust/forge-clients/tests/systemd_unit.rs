use forge_clients::process::boot::memory::MemoryProcessClient;
use forge_clients::process::{ProcessError, TimeoutPolicy};
use forge_clients::systemd::*;
use std::time::Duration;

#[test]
fn builds_exact_systemctl_and_journalctl_argv() {
    let mem = MemoryProcessClient::new();
    for _ in 0..7 {
        mem.push_exit(0, b"active\n", b"");
    }
    let client = SystemdClient::with_default_policy(mem.clone());
    let timeout = TimeoutPolicy::Bounded(Duration::from_secs(10));

    let sys_opts = SystemctlOptions::system("forge-host.service");
    let user_opts = SystemctlOptions::user("forge-agent.service");

    client.start(&sys_opts, timeout).unwrap();
    client.stop(&sys_opts, timeout).unwrap();
    client.restart(&user_opts, timeout).unwrap();
    client.is_active(&sys_opts, timeout).unwrap();
    client.is_enabled(&sys_opts, timeout).unwrap();
    let status = client.status(&user_opts, timeout).unwrap();
    assert_eq!(status.stdout, "active\n");
    let journal = client
        .journalctl(
            &JournalctlOptions {
                scope: SystemdScope::User,
                extra_args: vec!["-o".into(), "short-iso".into()],
                ..JournalctlOptions::new("forge-agent.service", 250)
            },
            timeout,
        )
        .unwrap();
    assert_eq!(journal.stdout, "active\n");

    let reqs = mem.recorded_requests();
    assert_eq!(reqs.len(), 7);
    assert_eq!(
        reqs[0].argv,
        vec!["systemctl", "start", "forge-host.service"]
    );
    assert_eq!(
        reqs[1].argv,
        vec!["systemctl", "stop", "forge-host.service"]
    );
    assert_eq!(
        reqs[2].argv,
        vec!["systemctl", "--user", "restart", "forge-agent.service"]
    );
    assert_eq!(
        reqs[3].argv,
        vec!["systemctl", "is-active", "forge-host.service"]
    );
    assert_eq!(
        reqs[4].argv,
        vec!["systemctl", "is-enabled", "forge-host.service"]
    );
    assert_eq!(
        reqs[5].argv,
        vec![
            "systemctl",
            "--user",
            "status",
            "--no-pager",
            "forge-agent.service",
        ]
    );
    assert_eq!(
        reqs[6].argv,
        vec![
            "journalctl",
            "--user",
            "--unit",
            "forge-agent.service",
            "-n",
            "250",
            "--no-pager",
            "-o",
            "short-iso",
        ]
    );
}

#[test]
fn rejects_empty_unit_and_zero_journal_lines_purely() {
    let mem = MemoryProcessClient::new();
    let client = SystemdClient::with_default_policy(mem.clone());
    let timeout = TimeoutPolicy::Bounded(Duration::from_secs(5));

    assert!(matches!(
        client.start(&SystemctlOptions::system(""), timeout),
        Err(ProcessError::InvalidRequest(_))
    ));
    assert!(matches!(
        client.journalctl(&JournalctlOptions::new("forge.service", 0), timeout),
        Err(ProcessError::InvalidRequest(_))
    ));
    assert!(mem.recorded_requests().is_empty());
}
