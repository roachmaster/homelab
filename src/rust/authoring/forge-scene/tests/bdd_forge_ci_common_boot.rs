use forge_core::bootstrap::Registry;
use forge_core::io_client::IoClient;
use forge_core::provider::{Factory, InstanceProvider, Singleton, Transient};
use forge_ci_common::boot::memory::{MemoryJenkinsFs, StubConnection, StubTransport};
use forge_ci_common::boot::{
    register, register_with, BootError, Config, DispatchIoRequest, JenkinsFsRequest,
    JenkinsFsResponse,
};
use forge_ci_common::{Config as ClientConfig, Credentials, Request, Response};
use forge_scene::bdd::{ensure, verify, Steps};
use std::path::PathBuf;

const FEATURE: &str = include_str!("../features/forge_ci_common_boot.feature");

#[derive(Default)]
struct World {
    freeze_failed: bool,
    register_ok: bool,
    construction_failed: bool,
    executors: Option<u32>,
    dispatch_status: Option<i64>,
    config_loaded: bool,
}

fn sample_config() -> Config {
    Config::new(
        ClientConfig::new("http://127.0.0.1:18084").expect("valid loopback url"),
        Credentials::new("jenkins-bot", "token-123").expect("valid creds"),
    )
}

fn steps() -> Steps<World> {
    Steps::new()
        .given(
            "the Jenkins boot group needs a store binding when store persistence is enabled",
            |_: &mut World, _| Ok(()),
        )
        .given(
            "the Jenkins boot module can validate file paths without touching disk",
            |_, _| Ok(()),
        )
        .given(
            "the Jenkins boot module can wire transport, emitter, and filesystem doubles",
            |_, _| Ok(()),
        )
        .when(
            "Jenkins is staged alone with store required and frozen",
            |w, _| {
                let reg = Registry::new()
                    .register(
                        register(sample_config().with_store_required(true))
                            .map_err(|e| e.to_string())?,
                    )
                    .map_err(|e| e.to_string())?;
                w.freeze_failed = reg.freeze().is_err();
                Ok(())
            },
        )
        .when(
            "Jenkins is staged with a nonexistent absolute config path",
            |w, _| {
                let cfg = sample_config().with_config_path("/nonexistent/jenkins-boot-bdd.json");
                let group = register(cfg).map_err(|e| e.to_string())?;
                w.register_ok = true;
                let frozen = Registry::new()
                    .register(group)
                    .map_err(|e| e.to_string())?
                    .freeze()
                    .map_err(|e| e.to_string())?;
                let ((), f) = frozen.into_factories();
                w.construction_failed =
                    matches!(f.provisioning.create(), Err(BootError::Construction(_)));
                Ok(())
            },
        )
        .when(
            "Jenkins is registered with in-memory doubles and each provider executes a request",
            |w, _| {
                let transport = StubTransport::json(
                    200,
                    r#"{"useSecurity":true,"numExecutors":4}"#,
                    Some("2.492"),
                );
                let emitter = StubConnection::ok(202, b"{\"queued\":true}");
                let fs = MemoryJenkinsFs::new();
                fs.seed("/etc/forge/jenkins.json", b"{\"owner\":\"leonardo\"}");

                let frozen = Registry::new()
                    .register(
                        register_with(sample_config(), transport, emitter, fs)
                            .map_err(|e| e.to_string())?,
                    )
                    .map_err(|e| e.to_string())?
                    .freeze()
                    .map_err(|e| e.to_string())?;
                let ((), f) = frozen.into_factories();
                let client_provider = Singleton::new(f.client.create().map_err(|e| e.to_string())?);
                if let Response::Controller(info) = client_provider
                    .acquire()
                    .unwrap()
                    .execute(Request::Controller)
                    .map_err(|e| e.to_string())?
                {
                    w.executors = Some(info.num_executors);
                }
                let emitter_provider = Transient::new(f.emitter);
                let resp = emitter_provider
                    .acquire()
                    .map_err(|e| e.to_string())?
                    .execute(DispatchIoRequest {
                        path: "/v1/dispatch".into(),
                        body: b"{}".to_vec(),
                        headers: vec![],
                    })
                    .map_err(|e| e.to_string())?;
                w.dispatch_status = Some(resp.status);

                let fs_provider =
                    Singleton::new(f.provisioning.create().map_err(|e| e.to_string())?);
                let fs_resp = fs_provider
                    .acquire()
                    .unwrap()
                    .execute(JenkinsFsRequest::ReadFile(PathBuf::from(
                        "/etc/forge/jenkins.json",
                    )))
                    .map_err(|e| e.to_string())?;
                w.config_loaded = matches!(fs_resp, JenkinsFsResponse::Bytes(b) if !b.is_empty());
                Ok(())
            },
        )
        .then(
            "freeze fails because the store binding is missing",
            |w, _| ensure(w.freeze_failed, "freeze succeeded without store binding"),
        )
        .then(
            "staging succeeds while provisioning factory creation reports a construction error",
            |w, _| {
                ensure(w.register_ok, "register failed")?;
                ensure(w.construction_failed, "expected BootError::Construction")
            },
        )
        .then(
            "the controller info, dispatch status, and config bytes are all returned",
            |w, _| {
                ensure(w.executors == Some(4), "unexpected executors")?;
                ensure(w.dispatch_status == Some(202), "unexpected dispatch status")?;
                ensure(w.config_loaded, "config bytes not loaded")
            },
        )
}

#[test]
fn forge_ci_common_boot_feature() {
    let report = verify(FEATURE, &steps())
        .unwrap_or_else(|errors| panic!("forge_ci_common_boot.feature failed:\n{errors}"));
    assert_eq!(report.scenarios, 3);
}
