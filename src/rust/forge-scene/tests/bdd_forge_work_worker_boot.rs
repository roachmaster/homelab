use forge_core::bootstrap::Registry;
use forge_core::io_client::IoClient;
use forge_core::provider::{Factory, InstanceProvider, Singleton, Transient};
use forge_scene::bdd::{ensure, verify, Steps};
use forge_work::worker::boot::memory::{FakeProcessExec, FakeStore, FakeWorkspaceFs};
use forge_work::worker::boot::{
    register, register_with, Config, WorkerStoreRequest, WorkerStoreResponse, WorkspaceFsRequest,
};
use forge_work::worker::ports_runtime::GitRunner;
use serde_json::json;
use std::path::{Path, PathBuf};

const FEATURE: &str = include_str!("../features/forge_work_worker_boot.feature");

#[derive(Default)]
struct World {
    freeze_failed: bool,
    git_ok: bool,
    fs_ok: bool,
    claim_ok: bool,
}

fn steps() -> Steps<World> {
    Steps::new()
        .given(
            "the work-worker boot group needs upstream store and usage bindings",
            |_: &mut World, _| Ok(()),
        )
        .given(
            "the work-worker boot module can wire process, workspace, and store doubles",
            |_, _| Ok(()),
        )
        .when("work-worker is staged alone and frozen", |w, _| {
            let reg = Registry::new()
                .register(register(Config::default()).map_err(|e| e.to_string())?)
                .map_err(|e| e.to_string())?;
            w.freeze_failed = reg.freeze().is_err();
            Ok(())
        })
        .when(
            "work-worker is registered with memory doubles and executes git, FS, and claim calls",
            |w, _| {
                let exec = FakeProcessExec::ok(0, b"cafebabe\n", b"");
                let fs = FakeWorkspaceFs::new();
                let store = FakeStore::new();
                store.push_lease(json!({"lease_id": "l-1"}));

                let frozen = Registry::new()
                    .register(
                        register_with(Config::default(), exec, fs, store)
                            .map_err(|e| e.to_string())?,
                    )
                    .map_err(|e| e.to_string())?
                    .freeze()
                    .map_err(|e| e.to_string())?;
                let ((), f) = frozen.into_factories();
                let rt_prov = Singleton::new(f.runtime.create().map_err(|e| e.to_string())?);
                let rt = rt_prov.acquire().unwrap();
                let mut git = rt.git_runner();
                w.git_ok = git
                    .git(Path::new("/tmp/repo"), &["rev-parse", "HEAD"])
                    .map_err(|e| format!("{e:?}"))?
                    == "cafebabe\n";
                rt.workspace_fs
                    .execute(WorkspaceFsRequest::WriteBytes {
                        path: PathBuf::from("/var/lib/forge/workspaces/ok.txt"),
                        bytes: b"ok".to_vec(),
                    })
                    .map_err(|e| format!("{e:?}"))?;
                w.fs_ok = true;
                let wk_prov = Transient::new(f.worker);
                let wk = wk_prov.acquire().map_err(|e| e.to_string())?;
                w.claim_ok = matches!(
                    wk.store
                        .execute(WorkerStoreRequest::Claim {
                            worker_id: "w-1".into(),
                        })
                        .map_err(|e| format!("{e:?}"))?,
                    WorkerStoreResponse::Claimed(Some(_))
                );
                Ok(())
            },
        )
        .then(
            "freeze fails because required bindings are absent",
            |w, _| ensure(w.freeze_failed, "expected freeze failure"),
        )
        .then("each port returns the expected in-memory result", |w, _| {
            ensure(w.git_ok, "git output mismatch")?;
            ensure(w.fs_ok, "fs write failed")?;
            ensure(w.claim_ok, "claim did not return seeded lease")
        })
}

#[test]
fn forge_work_worker_boot_feature() {
    let report = verify(FEATURE, &steps())
        .unwrap_or_else(|errors| panic!("forge_work_worker_boot.feature failed:\n{errors}"));
    assert_eq!(report.scenarios, 2);
}
