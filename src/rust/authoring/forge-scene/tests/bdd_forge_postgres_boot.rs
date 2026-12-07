use forge_core::bootstrap::Registry;
use forge_core::io_client::IoClient;
use forge_core::provider::{Factory, InstanceProvider, Singleton};
use forge_postgres::boot::memory::MemoryProofFs;
use forge_postgres::boot::{
    register, register_with, BootError, Config, ProofFsRequest, ProofFsResponse,
};
use forge_scene::bdd::{ensure, verify, Steps};
use std::path::PathBuf;

#[path = "bdd_forge_postgres_boot/crud.rs"]
mod crud;
#[path = "bdd_forge_postgres_boot/delivery_fence.rs"]
mod delivery_fence;
#[path = "bdd_forge_postgres_boot/external_api.rs"]
mod external_api;
#[path = "bdd_forge_postgres_boot/scripted_db.rs"]
mod scripted_db;
#[path = "bdd_forge_postgres_boot/work_store.rs"]
mod work_store;
#[path = "bdd_forge_postgres_boot/workflow_coordinator.rs"]
mod workflow_coordinator;

const FEATURE: &str = include_str!("../features/forge_postgres_boot.feature");

#[derive(Default)]
struct World {
    register_ok: bool,
    construction_failed: bool,
    bytes_match: bool,
}

fn steps() -> Steps<World> {
    Steps::new()
        .given(
            "the Postgres boot module can validate paths without connecting or touching disk",
            |_: &mut World, _| Ok(()),
        )
        .given(
            "the Postgres boot module can wire an in-memory proof filesystem double",
            |_, _| Ok(()),
        )
        .when(
            "Postgres is staged with a nonexistent proof directory",
            |w, _| {
                let mut cfg = Config::new("leonardo");
                cfg.proof_root = PathBuf::from("/nonexistent/forge-pg-bdd-proofs");
                let group = register(cfg).map_err(|e| e.to_string())?;
                w.register_ok = true;
                let frozen = Registry::new()
                    .register(group)
                    .map_err(|e| e.to_string())?
                    .freeze()
                    .map_err(|e| e.to_string())?;
                let ((), f) = frozen.into_factories();
                w.construction_failed = matches!(f.fs.create(), Err(BootError::Construction(_)));
                Ok(())
            },
        )
        .when(
            "Postgres is registered with a memory proof double and writes then reads a proof",
            |w, _| {
                let fs = MemoryProofFs::new();
                let frozen = Registry::new()
                    .register(
                        register_with(Config::new("leonardo"), fs).map_err(|e| e.to_string())?,
                    )
                    .map_err(|e| e.to_string())?
                    .freeze()
                    .map_err(|e| e.to_string())?;
                let ((), f) = frozen.into_factories();
                let prov = Singleton::new(f.fs.create().map_err(|e| e.to_string())?);
                let client = prov.acquire().unwrap();
                let path = PathBuf::from("/var/lib/forge/proofs/p.json");
                client
                    .execute(ProofFsRequest::WriteBytes {
                        path: path.clone(),
                        bytes: b"{\"ok\":1}".to_vec(),
                    })
                    .map_err(|e| e.to_string())?;
                let out = client
                    .execute(ProofFsRequest::ReadBytes(path))
                    .map_err(|e| e.to_string())?;
                w.bytes_match = out == ProofFsResponse::Bytes(b"{\"ok\":1}".to_vec());
                Ok(())
            },
        )
        .then(
            "staging succeeds while proof filesystem creation reports a construction error",
            |w, _| {
                ensure(w.register_ok, "register failed")?;
                ensure(w.construction_failed, "expected BootError::Construction")
            },
        )
        .then("the exact proof bytes are returned", |w, _| {
            ensure(w.bytes_match, "proof bytes did not match")
        })
}

#[test]
fn forge_postgres_boot_feature() {
    let report = verify(FEATURE, &steps())
        .unwrap_or_else(|errors| panic!("forge_postgres_boot.feature failed:\n{errors}"));
    assert_eq!(report.scenarios, 2);
}
