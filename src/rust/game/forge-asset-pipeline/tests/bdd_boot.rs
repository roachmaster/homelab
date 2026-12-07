use forge_asset_pipeline::boot::memory::{MemoryAssetFs, MemoryRasterProcess};
use forge_asset_pipeline::boot::{register, register_with, BootError, Config};
use forge_asset_pipeline::{AssetFsRequest, AssetFsResponse, RasterProcRequest};
use forge_core::bootstrap::Registry;
use forge_core::io_client::IoClient;
use forge_core::provider::{Factory, InstanceProvider, Singleton, Transient};
use forge_scene::bdd::{ensure, verify, Steps};
use std::collections::BTreeMap;
use std::path::PathBuf;

const FEATURE: &str =
    include_str!("../../../authoring/forge-scene/features/forge_asset_cook_boot.feature");

#[derive(Default)]
struct World {
    register_ok: bool,
    construction_failed: bool,
    bytes_ok: bool,
    proc_ok: bool,
}

fn steps() -> Steps<World> {
    Steps::new()
        .given(
            "the asset-cook boot module can validate paths without touching disk",
            |_: &mut World, _| Ok(()),
        )
        .given(
            "the asset-cook boot module can wire FS and rasterizer doubles",
            |_, _| Ok(()),
        )
        .when(
            "asset-cook is staged with a nonexistent repository directory",
            |w, _| {
                let cfg = Config {
                    repo_root: PathBuf::from("/nonexistent/bdd-asset-cook-repo"),
                    default_scale: 4,
                };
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
            "asset-cook is registered with memory doubles and reads a level and rasterizer reply",
            |w, _| {
                let fs = MemoryAssetFs::new();
                fs.seed("/assets/level.json", b"{\"w\":32}".to_vec());
                let proc = MemoryRasterProcess::ok("atlas-ok");
                let frozen = Registry::new()
                    .register(
                        register_with(Config::default(), fs, proc).map_err(|e| e.to_string())?,
                    )
                    .map_err(|e| e.to_string())?
                    .freeze()
                    .map_err(|e| e.to_string())?;
                let ((), f) = frozen.into_factories();
                let fs_p = Singleton::new(f.fs.create().map_err(|e| e.to_string())?);
                let out = fs_p
                    .acquire()
                    .unwrap()
                    .execute(AssetFsRequest::ReadBytes(PathBuf::from(
                        "/assets/level.json",
                    )))
                    .map_err(|e| e.to_string())?;
                w.bytes_ok = out == AssetFsResponse::Bytes(b"{\"w\":32}".to_vec());

                let proc_p = Transient::new(f.process);
                let res = proc_p
                    .acquire()
                    .map_err(|e| e.to_string())?
                    .execute(RasterProcRequest {
                        program: "magick".into(),
                        args: vec![],
                        env_overrides: BTreeMap::new(),
                    })
                    .map_err(|e| e.to_string())?;
                w.proc_ok = res.stdout == "atlas-ok";
                Ok(())
            },
        )
        .then(
            "staging succeeds while filesystem factory creation reports a construction error",
            |w, _| {
                ensure(w.register_ok, "register failed")?;
                ensure(w.construction_failed, "expected BootError::Construction")
            },
        )
        .then(
            "the level bytes and rasterizer output are returned",
            |w, _| {
                ensure(w.bytes_ok, "level bytes mismatch")?;
                ensure(w.proc_ok, "rasterizer output mismatch")
            },
        )
}

#[test]
fn forge_asset_cook_boot_feature() {
    let report = verify(FEATURE, &steps())
        .unwrap_or_else(|errors| panic!("forge_asset_cook_boot.feature failed:\n{errors}"));
    assert_eq!(report.scenarios, 2);
}
