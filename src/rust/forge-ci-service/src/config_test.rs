use super::*;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

#[test]
fn validates_loopback_token_paths_and_bounds_purely() {
    let valid =
        ServiceConfig::default_for_state_dir("/var/lib/forge-ci-service", "0123456789abcdef0123");
    assert!(valid.validate().is_ok());

    let mut non_loopback = valid.clone();
    non_loopback.bind_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 8792);
    assert!(non_loopback.validate().is_err());

    let mut v6_loopback = valid.clone();
    v6_loopback.bind_addr = SocketAddr::new(IpAddr::V6(Ipv6Addr::LOCALHOST), 8792);
    assert!(v6_loopback.validate().is_err());

    let mut short_token = valid.clone();
    short_token.bearer_token = "short".into();
    assert!(short_token.validate().is_err());

    let mut rel_state = valid.clone();
    rel_state.state_dir = PathBuf::from("relative/state");
    assert!(rel_state.validate().is_err());

    let mut parent_state = valid.clone();
    parent_state.state_dir = PathBuf::from("/var/lib/../escape");
    assert!(parent_state.validate().is_err());

    let mut rel_cmd = valid.clone();
    rel_cmd.check_command = vec!["forge-native-ci-check".into()];
    assert!(rel_cmd.validate().is_err());

    let mut bad_timeout = valid;
    bad_timeout.timeout_seconds = 0;
    assert!(bad_timeout.validate().is_err());
}
