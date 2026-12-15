use forge_core::bootstrap::Registry;
use forge_core::io_client::IoClient;
use forge_core::provider::{Factory, InstanceProvider, Singleton, Transient};
use forge_portal_web::boot::memory::{
    MemoryAssetsClient, MemoryInspectionClient, MemoryRelayClient,
};
use forge_portal_web::boot::{
    register, register_with, AssetReadRequest, Config, RelayKind, RelayRequest,
};
use forge_portal_web::{HostConfig, HostLimits, SessionAuth};
use forge_scene::bdd::{ensure, verify, Steps};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;

const FEATURE: &str =
    include_str!("../../../authoring/forge-scene/features/forge_ide_web_host_boot.feature");

fn sample_host() -> HostConfig {
    use forge_portal_web::NodeConfig;
    use forge_remote::Target;
    use forge_remote_https::{ClientConfig, Credentials, Limits};
    HostConfig {
        bind: SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0),
        public_origin: None,
        access: None,
        session_auth: SessionAuth::Pairing,
        assets: PathBuf::from("/tmp"),
        alternate_cooked_assets: None,
        cooked_replay_archive: None,
        chat: None,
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

#[derive(Default)]
struct World {
    freeze_failed: bool,
    asset_ok: bool,
    relay_status: Option<u16>,
}

fn steps() -> Steps<World> {
    Steps::new()
        .given(
            "the web host boot group needs upstream HTTPS and asset bindings",
            |_: &mut World, _| Ok(()),
        )
        .given(
            "the web host boot module can bind in-memory asset and relay doubles",
            |_, _| Ok(()),
        )
        .when("the web host is staged alone and frozen", |w, _| {
            let reg = Registry::new()
                .register(register(Config::new(sample_host())).map_err(|e| e.to_string())?)
                .map_err(|e| e.to_string())?;
            w.freeze_failed = reg.freeze().is_err();
            Ok(())
        })
        .when(
            "the web host is registered with memory doubles and executes asset and relay requests",
            |w, _| {
                let assets = MemoryAssetsClient::new();
                assets.seed("/app.js", b"console.log('ok');");
                let relays = MemoryRelayClient::new();
                relays.seed(RelayKind::Usage, "/v1/usage", 200, b"{\"ok\":true}");
                let frozen = Registry::new()
                    .register(
                        register_with(
                            Config::standalone(sample_host()),
                            assets,
                            relays,
                            MemoryInspectionClient::forbidden(),
                        )
                        .map_err(|e| e.to_string())?,
                    )
                    .map_err(|e| e.to_string())?
                    .freeze()
                    .map_err(|e| e.to_string())?;
                let ((), f) = frozen.into_factories();
                let a = Singleton::new(f.assets.create().map_err(|e| e.to_string())?);
                let out = a
                    .acquire()
                    .unwrap()
                    .execute(AssetReadRequest {
                        path: "/app.js".into(),
                    })
                    .map_err(|e| e.to_string())?;
                w.asset_ok = out.bytes == b"console.log('ok');";
                let r = Transient::new(f.relays);
                let resp = r
                    .acquire()
                    .map_err(|e| e.to_string())?
                    .execute(RelayRequest {
                        kind: RelayKind::Usage,
                        method: "GET".into(),
                        path: "/v1/usage".into(),
                        body: Vec::new(),
                    })
                    .map_err(|e| e.to_string())?;
                w.relay_status = Some(resp.status);
                Ok(())
            },
        )
        .then(
            "freeze fails because upstream bindings are absent",
            |w, _| ensure(w.freeze_failed, "expected freeze failure"),
        )
        .then(
            "the seeded asset bytes and relay payload are returned",
            |w, _| {
                ensure(w.asset_ok, "asset bytes mismatch")?;
                ensure(w.relay_status == Some(200), "relay status mismatch")
            },
        )
}

#[test]
fn forge_ide_web_host_boot_feature() {
    let report = verify(FEATURE, &steps())
        .unwrap_or_else(|errors| panic!("forge_ide_web_host_boot.feature failed:\n{errors}"));
    assert_eq!(report.scenarios, 2);
}
