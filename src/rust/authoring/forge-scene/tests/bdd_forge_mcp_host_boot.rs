use forge_core::bootstrap::Registry;
use forge_core::io_client::IoClient;
use forge_core::provider::{Factory, InstanceProvider, Singleton};
use forge_mcp::host::boot::memory::MemoryClient;
use forge_mcp::host::boot::{register, register_with, Config};
use forge_mcp::host::FakePort;
use forge_mcp::{McRequest, McResponse, WorkView};
use forge_scene::bdd::{ensure, verify, Steps};

const FEATURE: &str = include_str!("../features/forge_mcp_host_boot.feature");

#[derive(Default)]
struct World {
    freeze_failed: bool,
    status: Option<String>,
}

fn steps() -> Steps<World> {
    Steps::new()
        .given(
            "the MCP host boot group needs the mission control binding",
            |_: &mut World, _| Ok(()),
        )
        .given(
            "the MCP host boot module can bind FakePort without network calls",
            |_, _| Ok(()),
        )
        .when("MCP host is staged alone and frozen", |w, _| {
            let reg = Registry::new()
                .register(register(Config::default()).map_err(|e| e.to_string())?)
                .map_err(|e| e.to_string())?;
            w.freeze_failed = reg.freeze().is_err();
            Ok(())
        })
        .when(
            "MCP host is registered with an in-memory client and queries a seeded task",
            |w, _| {
                let client = MemoryClient::new();
                client.seed_work(WorkView {
                    task_id: "t-7".into(),
                    status: "completed".into(),
                    agent_profile: "codex".into(),
                    base_revision: "abc".into(),
                });
                let frozen = Registry::new()
                    .register(
                        register_with(Config::default(), client, FakePort)
                            .map_err(|e| e.to_string())?,
                    )
                    .map_err(|e| e.to_string())?
                    .freeze()
                    .map_err(|e| e.to_string())?;
                let ((), f) = frozen.into_factories();
                let prov = Singleton::new(f.client.create().map_err(|e| e.to_string())?);
                if let McResponse::Work(v) = prov
                    .acquire()
                    .unwrap()
                    .execute(McRequest::WorkGet {
                        task_id: "t-7".into(),
                    })
                    .map_err(|e| format!("{e:?}"))?
                {
                    w.status = Some(v.status);
                }
                Ok(())
            },
        )
        .then(
            "freeze fails because the mission control binding is absent",
            |w, _| ensure(w.freeze_failed, "expected freeze failure"),
        )
        .then("the client returns the seeded task status", |w, _| {
            ensure(
                w.status.as_deref() == Some("completed"),
                format!("got {:?}", w.status),
            )
        })
}

#[test]
fn forge_mcp_host_boot_feature() {
    let report = verify(FEATURE, &steps())
        .unwrap_or_else(|errors| panic!("forge_mcp_host_boot.feature failed:\n{errors}"));
    assert_eq!(report.scenarios, 2);
}
