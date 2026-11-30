use forge_clients::ip::*;
use forge_clients::process::boot::memory::MemoryProcessClient;
use forge_clients::process::{ProcessError, TimeoutPolicy};
use std::time::Duration;

#[test]
fn builds_exact_ip_argv_for_addr_link_and_route_ops() {
    let mem = MemoryProcessClient::new();
    for _ in 0..6 {
        mem.push_exit(0, b"ok\n", b"");
    }
    let client = IpClient::with_default_policy(mem.clone());
    let timeout = TimeoutPolicy::Bounded(Duration::from_secs(5));

    client
        .addr_show(
            &IpInterfaceFilter {
                interface: Some("eth0".into()),
                extra_args: Vec::new(),
            },
            timeout,
        )
        .unwrap();
    client
        .addr_add(
            &IpAddrModifyOptions {
                interface: "eth0".into(),
                address: "10.0.0.2/24".into(),
                extra_args: Vec::new(),
            },
            timeout,
        )
        .unwrap();
    client
        .addr_del(
            &IpAddrModifyOptions {
                interface: "eth0".into(),
                address: "10.0.0.2/24".into(),
                extra_args: Vec::new(),
            },
            timeout,
        )
        .unwrap();
    client
        .link_show(&IpInterfaceFilter::default(), timeout)
        .unwrap();
    client
        .link_set(
            &IpLinkSetOptions {
                interface: "lo".into(),
                state: IpLinkState::Up,
                extra_args: vec!["mtu".into(), "1500".into()],
            },
            timeout,
        )
        .unwrap();
    client
        .route_show(
            &IpInterfaceFilter {
                interface: Some("eth0".into()),
                extra_args: vec!["table".into(), "main".into()],
            },
            timeout,
        )
        .unwrap();

    let reqs = mem.recorded_requests();
    assert_eq!(reqs.len(), 6);
    assert_eq!(reqs[0].argv, vec!["ip", "addr", "show", "dev", "eth0"]);
    assert_eq!(
        reqs[1].argv,
        vec!["ip", "addr", "add", "10.0.0.2/24", "dev", "eth0"]
    );
    assert_eq!(
        reqs[2].argv,
        vec!["ip", "addr", "del", "10.0.0.2/24", "dev", "eth0"]
    );
    assert_eq!(reqs[3].argv, vec!["ip", "link", "show"]);
    assert_eq!(
        reqs[4].argv,
        vec!["ip", "link", "set", "dev", "lo", "up", "mtu", "1500"]
    );
    assert_eq!(
        reqs[5].argv,
        vec!["ip", "route", "show", "dev", "eth0", "table", "main"]
    );
}

#[test]
fn rejects_empty_or_flag_like_interface_and_address_purely() {
    let mem = MemoryProcessClient::new();
    let client = IpClient::with_default_policy(mem.clone());
    let timeout = TimeoutPolicy::Bounded(Duration::from_secs(5));

    assert!(matches!(
        client.link_set(
            &IpLinkSetOptions {
                interface: "-bad".into(),
                state: IpLinkState::Down,
                extra_args: Vec::new(),
            },
            timeout,
        ),
        Err(ProcessError::InvalidRequest(_))
    ));
    assert!(matches!(
        client.addr_add(
            &IpAddrModifyOptions {
                interface: "lo".into(),
                address: "".into(),
                extra_args: Vec::new(),
            },
            timeout,
        ),
        Err(ProcessError::InvalidRequest(_))
    ));
    assert!(mem.recorded_requests().is_empty());
}
