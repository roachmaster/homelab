use forge_core::bootstrap::Registry;
use forge_core::io_client::IoClient;
use forge_core::provider::{Factory, InstanceProvider, Singleton, Transient};
use forge_doc_tools::boot::memory::{MemoryDocFs, MemoryDocProcess};
use forge_doc_tools::boot::{register, register_with, BootError, Config};
use forge_doc_tools::{DocFsRequest, DocFsResponse, DocProcRequest, EXPECTED_RENDERER};
use forge_scene::bdd::{ensure, verify, Steps};
use std::collections::BTreeMap;
use std::path::PathBuf;

const FEATURE: &str = include_str!("../../../forge-scene/features/forge_doc_tools_boot.feature");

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
            "the doc-tools boot module can validate paths without touching disk",
            |_: &mut World, _| Ok(()),
        )
        .given(
            "the doc-tools boot module can wire FS and process doubles",
            |_, _| Ok(()),
        )
        .when(
            "doc-tools is staged with a nonexistent repository directory",
            |w, _| {
                let cfg = Config {
                    repo_root: PathBuf::from("/nonexistent/bdd-doc-tools-repo"),
                    mermaid_renderer: EXPECTED_RENDERER.into(),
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
            "doc-tools is registered with memory doubles and reads a diagram and tool output",
            |w, _| {
                let fs = MemoryDocFs::new();
                fs.seed("/repo/flow.mmd", b"flowchart LR\nA-->B\n".to_vec());
                let proc = MemoryDocProcess::ok("svg-ok");
                let cfg = Config {
                    repo_root: PathBuf::from("/repo"),
                    mermaid_renderer: EXPECTED_RENDERER.into(),
                };
                let frozen = Registry::new()
                    .register(register_with(cfg, fs, proc).map_err(|e| e.to_string())?)
                    .map_err(|e| e.to_string())?
                    .freeze()
                    .map_err(|e| e.to_string())?;
                let ((), f) = frozen.into_factories();
                let fs_p = Singleton::new(f.fs.create().map_err(|e| e.to_string())?);
                let out = fs_p
                    .acquire()
                    .unwrap()
                    .execute(DocFsRequest::ReadBytes(PathBuf::from("/repo/flow.mmd")))
                    .map_err(|e| e.to_string())?;
                w.bytes_ok = out == DocFsResponse::Bytes(b"flowchart LR\nA-->B\n".to_vec());

                let proc_p = Transient::new(f.process);
                let res = proc_p
                    .acquire()
                    .map_err(|e| e.to_string())?
                    .execute(DocProcRequest {
                        program: "mmdc".into(),
                        args: vec![],
                        env_overrides: BTreeMap::new(),
                    })
                    .map_err(|e| e.to_string())?;
                w.proc_ok = res.stdout == "svg-ok";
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
            "the diagram bytes and renderer output are returned",
            |w, _| {
                ensure(w.bytes_ok, "diagram bytes mismatch")?;
                ensure(w.proc_ok, "renderer output mismatch")
            },
        )
}

#[test]
fn forge_doc_tools_boot_feature() {
    let report = verify(FEATURE, &steps())
        .unwrap_or_else(|errors| panic!("forge_doc_tools_boot.feature failed:\n{errors}"));
    assert_eq!(report.scenarios, 2);
}
