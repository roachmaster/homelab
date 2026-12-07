use forge_core::bootstrap::Registry;
use forge_core::io_client::IoClient;
use forge_core::provider::{Factory, InstanceProvider, Singleton};
use forge_mcp::boot::memory::{register as register_memory, FakePort, MemorySeed};
use forge_mcp::{McRequest, McResponse, WorkView};
use forge_scene::bdd::{ensure, verify, Steps};

const FEATURE: &str = include_str!("../features/forge_mcp_boot.feature");

#[derive(Default)]
struct World {
    status: Option<String>,
}

fn steps() -> Steps<World> {
    Steps::new()
        .given(
            "the MCP contract boot module can stage FakePort under the mission control binding",
            |_: &mut World, _| Ok(()),
        )
        .when(
            "FakePort is seeded with a task and queried through the frozen provider",
            |w, _| {
                let port = FakePort::new();
                port.seed_work(WorkView {
                    task_id: "t-42".into(),
                    status: "running".into(),
                    agent_profile: "codex".into(),
                    base_revision: "deadbeef".into(),
                });
                let frozen = Registry::new()
                    .register(register_memory(MemorySeed { port }).map_err(|e| e.to_string())?)
                    .map_err(|e| e.to_string())?
                    .freeze()
                    .map_err(|e| e.to_string())?;
                let ((), f) = frozen.into_factories();
                let prov = Singleton::new(f.mission_control.create().map_err(|e| e.to_string())?);
                if let McResponse::Work(view) = prov
                    .acquire()
                    .unwrap()
                    .execute(McRequest::WorkGet {
                        task_id: "t-42".into(),
                    })
                    .map_err(|e| format!("{e:?}"))?
                {
                    w.status = Some(view.status);
                }
                Ok(())
            },
        )
        .then("the provider returns the matching task view", |w, _| {
            ensure(
                w.status.as_deref() == Some("running"),
                format!("got {:?}", w.status),
            )
        })
}

#[test]
fn forge_mcp_boot_feature() {
    let report = verify(FEATURE, &steps())
        .unwrap_or_else(|errors| panic!("forge_mcp_boot.feature failed:\n{errors}"));
    assert_eq!(report.scenarios, 1);
}
