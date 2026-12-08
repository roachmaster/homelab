use crate::service::boot::config::{load_config_file, ServiceConfig, ServiceMode};
use forge_clients::fs::FsService;
use forge_clients::fs::MemoryFsClient;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::{Path, PathBuf};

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

    let mut rel_results = valid.clone();
    rel_results.results_root = PathBuf::from("relative/results");
    assert!(rel_results.validate().is_err());

    let mut parent_state = valid.clone();
    parent_state.state_dir = PathBuf::from("/var/lib/../escape");
    assert!(parent_state.validate().is_err());

    let mut rel_cmd = valid.clone();
    rel_cmd.check_command = vec!["forge-native-ci-check".into()];
    assert!(rel_cmd.validate().is_err());

    let mut planning = valid.clone();
    planning.mode = ServiceMode::Planning;
    assert!(planning.validate().is_err());
    planning.check_command.clear();
    assert!(planning.validate().is_ok());
    planning.mode = ServiceMode::Verification;
    assert!(planning.validate().is_err());

    let mut bad_timeout = valid;
    bad_timeout.timeout_seconds = 0;
    assert!(bad_timeout.validate().is_err());
}

#[test]
fn shipped_example_config_validates_through_binary_loader_and_avoids_portal_port() {
    let example_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../resources/deploy/mission-control/ci-service/ci-service.example.json");
    let raw = std::fs::read(&example_path).expect("shipped ci-service.example.json readable");

    let mem = MemoryFsClient::new();
    mem.seed_file("/etc/homelab-forge/ci-service/config.json", raw);
    mem.seed_file(
        "/etc/homelab-forge/ci-service/token",
        b"0123456789abcdef0123456789abcdef\n",
    );
    let fs = FsService::from_io(mem.clone());

    let cfg = load_config_file(&fs, Path::new("/etc/homelab-forge/ci-service/config.json"))
        .expect("shipped example config must pass binary load_config_file validation");
    assert_eq!(cfg.mode, ServiceMode::Verification);
    assert_eq!(cfg.bind_addr.port(), 8792);
    assert_ne!(cfg.bind_addr.port(), 8788, "must not take portal port 8788");
    assert!(cfg.bind_addr.ip().is_loopback());
    assert_eq!(
        cfg.check_command,
        vec![
            "/usr/bin/sudo",
            "-n",
            "--",
            "/usr/local/libexec/forge-native-ci-check"
        ]
    );
    assert_eq!(
        cfg.results_root,
        PathBuf::from("/var/lib/forge-provisioning/delivery-ci-results")
    );

    // Proof it can fail: unknown legacy key `listen_addr` or missing `results_root` fails closed.
    mem.seed_file(
        "/etc/homelab-forge/ci-service/bad.json",
        br#"{"listen_addr":"127.0.0.1:8788","state_dir":"/var/lib/forge-ci-service","check_command":["/bin/true"]}"#,
    );
    assert!(load_config_file(&fs, Path::new("/etc/homelab-forge/ci-service/bad.json")).is_err());
}
