use forge_core::bootstrap::Registry;
use forge_core::io_client::IoClient;
use forge_core::provider::{Factory, InstanceProvider, Singleton, Transient};
use forge_repo_tools::boot::memory::{MemoryQaDriver, MemoryRepoFs, MemoryRepoProcess};
use forge_repo_tools::boot::{register, register_with, BootError, Config};
use forge_repo_tools::{QaDriverOutcome, QaDriverRequest, RepoFsRequest, RepoFsResponse};
use forge_scene::bdd::{ensure, verify, Steps};
use std::collections::BTreeMap;
use std::path::PathBuf;

const FEATURE: &str = include_str!("../../forge-scene/features/forge_repo_tools_boot.feature");

#[derive(Default)]
struct World {
    register_ok: bool,
    construction_failed: bool,
    manifest_ok: bool,
    qa_passed: bool,
}

fn steps() -> Steps<World> {
    Steps::new()
        .given(
            "the repo-tools boot module can validate paths without touching disk",
            |_: &mut World, _| Ok(()),
        )
        .given(
            "the repo-tools boot module can wire FS, process, and QA driver doubles",
            |_, _| Ok(()),
        )
        .when(
            "repo-tools is staged with a nonexistent repository root",
            |w, _| {
                let group = register(Config::for_repo_root("/nonexistent/bdd-repo-tools-root"))
                    .map_err(|e| e.to_string())?;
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
            "repo-tools is registered with memory doubles and reads a manifest and QA outcome",
            |w, _| {
                let fs = MemoryRepoFs::new();
                fs.seed("/repo/Cargo.toml", b"[workspace]\n".to_vec());
                let proc = MemoryRepoProcess::ok(b"ok\n");
                let qa = MemoryQaDriver::returning(QaDriverOutcome::Passed);
                let frozen = Registry::new()
                    .register(
                        register_with(Config::for_repo_root("/repo"), fs, proc, qa)
                            .map_err(|e| e.to_string())?,
                    )
                    .map_err(|e| e.to_string())?
                    .freeze()
                    .map_err(|e| e.to_string())?;
                let ((), f) = frozen.into_factories();
                let fs_p = Singleton::new(f.fs.create().map_err(|e| e.to_string())?);
                let bytes = fs_p
                    .acquire()
                    .unwrap()
                    .execute(RepoFsRequest::ReadBytes(PathBuf::from("/repo/Cargo.toml")))
                    .map_err(|e| e.to_string())?;
                w.manifest_ok = bytes == RepoFsResponse::Bytes(b"[workspace]\n".to_vec());

                let qa_p = Transient::new(f.qa_driver);
                let outcome = qa_p
                    .acquire()
                    .map_err(|e| e.to_string())?
                    .execute(QaDriverRequest {
                        script: PathBuf::from("/repo/qa.mjs"),
                        assets: PathBuf::from("/repo/assets"),
                        agent: PathBuf::from("/repo/agent"),
                        fixture: PathBuf::from("/repo/fixture"),
                        browser_output: PathBuf::from("/tmp/out"),
                        env_overrides: BTreeMap::new(),
                        timeout_secs: 30,
                    })
                    .map_err(|e| e.to_string())?;
                w.qa_passed = outcome == QaDriverOutcome::Passed;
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
            "the manifest bytes and passed QA status are returned",
            |w, _| {
                ensure(w.manifest_ok, "manifest bytes mismatch")?;
                ensure(w.qa_passed, "QA driver did not pass")
            },
        )
}

#[test]
fn forge_repo_tools_boot_feature() {
    let report = verify(FEATURE, &steps())
        .unwrap_or_else(|errors| panic!("forge_repo_tools_boot.feature failed:\n{errors}"));
    assert_eq!(report.scenarios, 2);
}
