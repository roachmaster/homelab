//! Boot registry and factory conformance tests for `forge-ide-web-host`.

use crate::boot::memory::{
    self, MemoryAssetsClient, MemoryInspectionClient, MemoryRelayClient, MemorySeed,
};
use crate::boot::{
    register, register_with, AssetReadRequest, BootError, Config, HostConfig, RelayKind,
    RelayRequest, GROUP_ID, RELAYS_BINDING,
};
use crate::{HostLimits, SessionAuth};
use forge_core::bootstrap::{PreparedGroup, RegistrationError, Registry, ValidationError};
use forge_core::io_client::IoClient;
use forge_core::provider::{Factory, InstanceProvider, Singleton, Transient};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;

fn sample_host_config(assets: PathBuf) -> HostConfig {
    use crate::NodeConfig;
    use forge_remote::Target;
    use forge_remote_https::{ClientConfig, Credentials, Limits};
    HostConfig {
        bind: SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0),
        public_origin: None,
        access: None,
        session_auth: SessionAuth::Pairing,
        assets,
        alternate_cooked_assets: None,
        cooked_replay_archive: None,
        chat: None,
        #[cfg(feature = "studio-mount")]
        studio: None,
        work: None,
        usage: None,
        nodes: vec![NodeConfig {
            key: "lab".into(),
            label: "Lab".into(),
            write_projects: vec![],
            projects: vec!["workspace".into()],
            transport: ClientConfig::MutualTls {
                address: "127.0.0.1:1".parse().unwrap(),
                server_name: "localhost".into(),
                target: Target::new("node", "host").unwrap(),
                roots: vec![vec![1]],
                credentials: Credentials {
                    certificate_chain: vec![vec![1]],
                    private_key_pkcs8: vec![1],
                },
                limits: Limits::default(),
            },
        }],
        limits: HostLimits::default(),
    }
}

// Conformance Test 1: register() performs zero I/O (bad paths pass register, fail at create)
#[test]
fn conformance_register_performs_zero_io() {
    let mut bad = sample_host_config(PathBuf::from("/tmp"));
    bad.bind = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(0, 0, 0, 0)), 8080);
    assert!(matches!(
        register(Config::standalone(bad)),
        Err(BootError::Configuration(_))
    ));

    let missing_dir = PathBuf::from("/nonexistent/forge-ide-web-host-assets");
    let group = register(Config::standalone(sample_host_config(missing_dir)))
        .expect("register succeeds without touching disk");
    let frozen = Registry::new().register(group).unwrap().freeze().unwrap();
    let ((), factories) = frozen.into_factories();
    assert!(matches!(
        factories.assets.create(),
        Err(BootError::Construction(_))
    ));
}

// Conformance Test 2: duplicate group/binding rejection preserves Registry
#[test]
fn conformance_duplicate_rejection_preserves_registry() {
    let cfg = Config::standalone(sample_host_config(PathBuf::from("/tmp")));
    let reg = Registry::new()
        .register(register(cfg.clone()).unwrap())
        .unwrap();
    let dup = reg
        .register(register(cfg).unwrap())
        .expect_err("duplicate group rejected");
    assert_eq!(
        dup.reason(),
        &RegistrationError::DuplicateGroup(GROUP_ID.into())
    );
    assert_eq!(dup.original().group_count(), 1);

    let reg = dup.into_parts().0;
    let conflict = reg
        .register(
            PreparedGroup::new("forge.ide_web_host.conflict", &[RELAYS_BINDING], &[], ()).unwrap(),
        )
        .expect_err("conflicting binding rejected");
    assert_eq!(
        conflict.reason(),
        &RegistrationError::BindingConflict {
            binding: RELAYS_BINDING.into(),
            owner: GROUP_ID.into(),
        }
    );
    let frozen = conflict
        .into_parts()
        .0
        .freeze()
        .expect("registry preserved");
    assert_eq!(frozen.group_count(), 1);
}

// Conformance Test 3: missing or misordered requires fails at Registry::freeze()
#[test]
fn conformance_missing_or_misordered_requires_fails_at_freeze() {
    let cfg = Config::new(sample_host_config(PathBuf::from("/tmp")));
    let missing = Registry::new()
        .register(register(cfg.clone()).unwrap())
        .unwrap()
        .freeze()
        .expect_err("missing upstream bindings fails freeze");
    assert!(matches!(
        missing.reason(),
        ValidationError::MissingRequirement { group, .. } if group == GROUP_ID
    ));

    let misordered = Registry::new()
        .register(register(cfg).unwrap())
        .unwrap()
        .register(memory::register(MemorySeed::default()).unwrap())
        .unwrap()
        .freeze()
        .expect_err("misordered upstream group fails freeze");
    assert!(matches!(
        misordered.reason(),
        ValidationError::DependencyOrder { group, .. } if group == GROUP_ID
    ));
}

// Conformance Test 4: register -> freeze -> create -> acquire -> execute over memory doubles
#[test]
fn conformance_register_freeze_create_acquire_execute_over_memory_doubles() {
    let assets = MemoryAssetsClient::new();
    assets.seed("/index.html", b"<!doctype html>");
    let relays = MemoryRelayClient::new();
    relays.seed(RelayKind::Work, "/v1/tasks", 200, b"{\"tasks\":[]}");
    let inspection = MemoryInspectionClient::forbidden();

    let cfg = Config::standalone(sample_host_config(PathBuf::from("/tmp")));
    let frozen = Registry::new()
        .register(register_with(cfg, assets, relays, inspection).unwrap())
        .unwrap()
        .freeze()
        .unwrap();
    let ((), f) = frozen.into_factories();

    let assets_prov = Singleton::new(f.assets.create().unwrap());
    let html = assets_prov
        .acquire()
        .unwrap()
        .execute(AssetReadRequest {
            path: "/index.html".into(),
        })
        .unwrap();
    assert_eq!(html.bytes, b"<!doctype html>");

    let relay_prov = Transient::new(f.relays);
    let resp = relay_prov
        .acquire()
        .unwrap()
        .execute(RelayRequest {
            kind: RelayKind::Work,
            method: "GET".into(),
            path: "/v1/tasks".into(),
            body: Vec::new(),
        })
        .unwrap();
    assert_eq!(resp.status, 200);
    assert_eq!(resp.body, b"{\"tasks\":[]}");
}
