#![cfg(unix)]

use forge_agent::driver::benchmark::Case;
use forge_agent::driver::boot::memory::{MemoryBenchmarkClient, MemoryCommandPolicyClient};
use forge_agent::driver::boot::{
    register, register_with, BenchmarkRequest, BenchmarkResponse, BootError, CommandPolicyRequest,
    Config,
};
use forge_core::bootstrap::Registry;
use forge_core::io_client::IoClient;
use forge_core::provider::{Factory, InstanceProvider, Singleton, Transient};
use forge_scene::bdd::{ensure, verify, Steps};
use std::collections::BTreeMap;
use std::path::PathBuf;

const FEATURE: &str =
    include_str!("../../../../../forge-scene/features/forge_agent_driver_boot.feature");

#[derive(Default)]
struct World {
    register_ok: bool,
    construction_failed: bool,
    cases_loaded: bool,
    stdout: Option<String>,
}

fn steps() -> Steps<World> {
    Steps::new()
        .given(
            "the agent-driver boot module can validate paths without touching disk",
            |_: &mut World, _| Ok(()),
        )
        .given(
            "the agent-driver boot module can wire benchmark and command-policy doubles",
            |_, _| Ok(()),
        )
        .when(
            "the agent-driver is staged with a nonexistent token file",
            |w, _| {
                let cfg = Config::new("/nonexistent/bdd-agent-driver.token", "/var/lib/runs");
                let group = register(cfg).map_err(|e| e.to_string())?;
                w.register_ok = true;
                let frozen = Registry::new()
                    .register(group)
                    .map_err(|e| e.to_string())?
                    .freeze()
                    .map_err(|e| e.to_string())?;
                let ((), f) = frozen.into_factories();
                w.construction_failed =
                    matches!(f.benchmark.create(), Err(BootError::Construction(_)));
                Ok(())
            },
        )
        .when(
            "the agent-driver is registered with memory doubles and runs a fixture lookup and command",
            |w, _| {
                let bench = MemoryBenchmarkClient::new();
                bench.seed_cases(
                    "/fixtures/cases.yaml",
                    vec![Case {
                        id: "bdd-1".into(),
                        task: "count".into(),
                        files: BTreeMap::from([("f.txt".into(), "x\n".into())]),
                        reference: "wc -l f.txt".into(),
                        stdout: "1 f.txt\n".into(),
                    }],
                );
                let policy = MemoryCommandPolicyClient::returning("1 f.txt\n");
                let frozen = Registry::new()
                    .register(
                        register_with(Config::default(), bench, policy)
                            .map_err(|e| e.to_string())?,
                    )
                    .map_err(|e| e.to_string())?
                    .freeze()
                    .map_err(|e| e.to_string())?;
                let ((), f) = frozen.into_factories();
                let bp = Singleton::new(f.benchmark.create().map_err(|e| e.to_string())?);
                let loaded = bp
                    .acquire()
                    .unwrap()
                    .execute(BenchmarkRequest::LoadCases {
                        path: PathBuf::from("/fixtures/cases.yaml"),
                    })
                    .map_err(|e| e.to_string())?;
                w.cases_loaded = matches!(loaded, BenchmarkResponse::Cases(c) if c.len() == 1);

                let pp = Transient::new(f.command_policy);
                let res = pp
                    .acquire()
                    .map_err(|e| e.to_string())?
                    .execute(CommandPolicyRequest {
                        command: "wc -l f.txt".into(),
                        files: vec!["f.txt".into()],
                        directory: PathBuf::from("/tmp/fixture"),
                        uid: 65534,
                        gid: 65534,
                    })
                    .map_err(|e| e.to_string())?;
                w.stdout = Some(res.stdout);
                Ok(())
            },
        )
        .then(
            "staging succeeds while benchmark factory creation reports a construction error",
            |w, _| {
                ensure(w.register_ok, "register failed")?;
                ensure(w.construction_failed, "expected BootError::Construction")
            },
        )
        .then(
            "the seeded fixture and parsed command output are returned",
            |w, _| {
                ensure(w.cases_loaded, "fixture not loaded")?;
                ensure(
                    w.stdout.as_deref() == Some("1 f.txt\n"),
                    format!("got {:?}", w.stdout),
                )
            },
        )
}

#[test]
fn forge_agent_driver_boot_feature() {
    let report = verify(FEATURE, &steps())
        .unwrap_or_else(|errors| panic!("forge_agent_driver_boot.feature failed:\n{errors}"));
    assert_eq!(report.scenarios, 2);
}
