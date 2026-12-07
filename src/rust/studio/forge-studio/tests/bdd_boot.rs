use forge_core::bootstrap::Registry;
use forge_core::io_client::IoClient;
use forge_core::provider::{Factory, InstanceProvider, Singleton, Transient};
use forge_scene::bdd::{ensure, verify, Steps};
use forge_studio::boot::memory::{MemoryStudioArtifacts, MemoryStudioStore};
use forge_studio::boot::{
    register, register_with, BootError, Config, StudioArtifactRequest, StudioArtifactResponse,
    StudioStoreRequest, StudioStoreResponse,
};
use forge_studio::store::BuildRow;

const FEATURE: &str =
    include_str!("../../../authoring/forge-scene/features/forge_studio_boot.feature");

#[derive(Default)]
struct World {
    register_ok: bool,
    construction_failed: bool,
    build_ok: bool,
    asset_ok: bool,
}

fn steps() -> Steps<World> {
    Steps::new()
        .given(
            "the Studio boot module can validate paths without touching disk",
            |_: &mut World, _| Ok(()),
        )
        .given(
            "the Studio boot module can wire in-memory store and artifact doubles",
            |_, _| Ok(()),
        )
        .when(
            "Studio is staged with a nonexistent artifact directory",
            |w, _| {
                let cfg = Config::new(
                    "postgresql://forge_studio@127.0.0.1:5432/forge_game",
                    "/nonexistent/studio-bdd-artifacts",
                );
                let group = register(cfg).map_err(|e| e.to_string())?;
                w.register_ok = true;
                let frozen = Registry::new()
                    .register(group)
                    .map_err(|e| e.to_string())?
                    .freeze()
                    .map_err(|e| e.to_string())?;
                let ((), f) = frozen.into_factories();
                w.construction_failed =
                    matches!(f.artifact.create(), Err(BootError::Construction(_)));
                Ok(())
            },
        )
        .when(
            "Studio is registered with memory doubles and reads a build and its preview file",
            |w, _| {
                let store = MemoryStudioStore::new();
                store.seed_build(BuildRow {
                    build_id: "b-9".into(),
                    node_alias: "mc".into(),
                    project_alias: "demo".into(),
                    revision: "rev9".into(),
                    profile: "web".into(),
                    source_recipe: "cook".into(),
                    intent_key: "ik-9".into(),
                    state: "ready".into(),
                    attempts: 1,
                    attempt_token: None,
                    artifact_digest: None,
                    artifact_bytes: Some(64),
                    events: Vec::new(),
                });
                let artifact = MemoryStudioArtifacts::new();
                artifact.seed("b-9", "index.html", b"<h1>preview</h1>");
                let frozen = Registry::new()
                    .register(
                        register_with(Config::default(), store, artifact)
                            .map_err(|e| e.to_string())?,
                    )
                    .map_err(|e| e.to_string())?
                    .freeze()
                    .map_err(|e| e.to_string())?;
                let ((), f) = frozen.into_factories();
                let sp = Singleton::new(f.store.create().map_err(|e| e.to_string())?);
                let br = sp
                    .acquire()
                    .unwrap()
                    .execute(StudioStoreRequest::Status {
                        node_alias: "mc".into(),
                        project_alias: "demo".into(),
                        build_id: "b-9".into(),
                        after_sequence: 0,
                    })
                    .map_err(|e| format!("{e:?}"))?;
                w.build_ok =
                    matches!(br, StudioStoreResponse::Build(Some(b)) if b.state == "ready");
                let ap = Transient::new(f.artifact);
                let ar = ap
                    .acquire()
                    .map_err(|e| e.to_string())?
                    .execute(StudioArtifactRequest::ReadPreviewFile {
                        build_id: "b-9".into(),
                        rel_path: "index.html".into(),
                    })
                    .map_err(|e| e.to_string())?;
                w.asset_ok = ar == StudioArtifactResponse::Bytes(b"<h1>preview</h1>".to_vec());
                Ok(())
            },
        )
        .then(
            "staging succeeds while artifact factory creation reports a construction error",
            |w, _| {
                ensure(w.register_ok, "register failed")?;
                ensure(w.construction_failed, "expected BootError::Construction")
            },
        )
        .then("the build state and preview bytes are returned", |w, _| {
            ensure(w.build_ok, "build state mismatch")?;
            ensure(w.asset_ok, "preview bytes mismatch")
        })
}

#[test]
fn forge_studio_boot_feature() {
    let report = verify(FEATURE, &steps())
        .unwrap_or_else(|errors| panic!("forge_studio_boot.feature failed:\n{errors}"));
    assert_eq!(report.scenarios, 2);
}
