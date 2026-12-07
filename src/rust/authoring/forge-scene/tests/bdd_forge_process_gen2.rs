//! Layer 3 voice-checked BDD scenarios for `forge-process` Generation 2:
//! 1. `GitClient` decorated over `forge_process::boot::register_with` +
//!    `MemoryProcessClient` pins studio-grade git env hygiene (`PATH=/usr/bin`,
//!    `GIT_CONFIG_GLOBAL=/dev/null`, `GIT_CONFIG_NOSYSTEM=1`,
//!    `GIT_TERMINAL_PROMPT=0`), bounded timeout, and `ProcessGroup { 2s, 2s }`.
//! 2. `forge_repo_tools::check_process_exec` rejects a vacuous 0-file scan over
//!    an empty `MemoryRepoFs` directory.

use forge_clients::git::{GitClient, GitPolicy};
use forge_clients::process::boot::memory::MemoryProcessClient;
use forge_clients::process::boot::{register_with, Config as ProcessConfig};
use forge_clients::process::{EnvPolicy, StdinPolicy, StdioPolicy, TeardownPolicy, TimeoutPolicy};
use forge_core::bootstrap::Registry;
use forge_core::provider::{Factory, InstanceProvider, Singleton};
use forge_repo_tools::boot::memory::MemoryRepoFs;
use forge_repo_tools::{check_process_exec, ProcessExecReport};
use forge_scene::bdd::{ensure, verify, Steps};
use std::path::{Path, PathBuf};
use std::time::Duration;

const FEATURE: &str = include_str!("../features/forge_process_gen2.feature");

#[derive(Default)]
struct World {
    proc_double: Option<MemoryProcessClient>,
    git_client: Option<GitClient<MemoryProcessClient>>,
    archive_bytes: Option<Vec<u8>>,
    repo_fs: Option<MemoryRepoFs>,
    exec_report: Option<ProcessExecReport>,
}

#[test]
fn forge_process_gen2_feature() {
    let steps = Steps::<World>::new()
        .given(
            "the process boot module can stage a memory process double for the git client",
            |w, _| {
                let cfg = ProcessConfig::default();
                let double = MemoryProcessClient::with_config(cfg.clone());
                double.push_exit(0, b"ustar-archive-payload", b"");

                let frozen = Registry::new()
                    .register(register_with(cfg, double.clone()).map_err(|e| e.to_string())?)
                    .map_err(|e| format!("register rejected: {:?}", e.reason()))?
                    .freeze()
                    .map_err(|e| format!("freeze failed: {:?}", e.reason()))?;
                let ((), factories) = frozen.into_factories();
                let provider = Singleton::new(
                    factories
                        .bounded
                        .create()
                        .map_err(|e| format!("create failed: {e}"))?,
                );
                let client = provider
                    .acquire()
                    .map_err(|e| format!("acquire failed: {e}"))?
                    .clone();
                let git = GitClient::new(client, GitPolicy::default().with_no_optional_locks(true));
                w.proc_double = Some(double);
                w.git_client = Some(git);
                Ok(())
            },
        )
        .given(
            "the repository guard can scan an empty workspace directory",
            |w, _| {
                w.repo_fs = Some(MemoryRepoFs::new());
                Ok(())
            },
        )
        .when(
            "the git client reads a repository archive at a fixed revision",
            |w, _| {
                let git = w.git_client.as_ref().ok_or("git client not staged")?;
                let bytes = git
                    .run_bytes(
                        Path::new("/repo"),
                        &["archive", "--format=tar", "deadbeef", "--", "dist"],
                    )
                    .map_err(|e| format!("git client failed: {e}"))?;
                w.archive_bytes = Some(bytes);
                Ok(())
            },
        )
        .when("the process exec guard inspects that directory", |w, _| {
            let fs = w.repo_fs.as_ref().ok_or("repo_fs not staged")?;
            let report = check_process_exec(fs, &PathBuf::from("/empty-workspace"))
                .map_err(|e| e.to_string())?;
            w.exec_report = Some(report);
            Ok(())
        })
        .then(
            "the recorded request pins git with cleared config variables and a bounded timeout",
            |w, _| {
                let double = w.proc_double.as_ref().ok_or("double not staged")?;
                let recorded = double.recorded_requests();
                ensure(
                    recorded.len() == 1,
                    format!("expected 1 recorded request, got {}", recorded.len()),
                )?;
                let req = &recorded[0];
                ensure(
                    req.argv.first().map(String::as_str) == Some("/usr/bin/git")
                        && req.argv.get(1).map(String::as_str) == Some("--no-optional-locks"),
                    format!("unexpected git argv: {:?}", req.argv),
                )?;
                ensure(
                    req.stdin == StdinPolicy::Null
                        && req.timeout == TimeoutPolicy::Bounded(Duration::from_secs(40))
                        && req.teardown
                            == TeardownPolicy::ProcessGroup {
                                grace: Duration::from_secs(2),
                                kill_wait: Duration::from_secs(2),
                            },
                    format!("unexpected git request policies: {req:?}"),
                )?;
                ensure(
                    matches!(
                        req.stdio,
                        StdioPolicy::Capture {
                            max_stdout: Some(16_777_216),
                            max_stderr: Some(1_048_576),
                            discard_stderr: false,
                        }
                    ),
                    format!("unexpected stdio policy: {:?}", req.stdio),
                )?;
                match &req.env {
                    EnvPolicy::Cleared { retain, set } => ensure(
                        retain.is_empty()
                            && set.get("PATH").map(String::as_str) == Some("/usr/bin")
                            && set.get("LANG").map(String::as_str) == Some("C")
                            && set.get("GIT_CONFIG_NOSYSTEM").map(String::as_str) == Some("1")
                            && set.get("GIT_CONFIG_GLOBAL").map(String::as_str)
                                == Some("/dev/null")
                            && set.get("GIT_TERMINAL_PROMPT").map(String::as_str) == Some("0"),
                        format!("unexpected cleared git env: {set:?}"),
                    ),
                    other => Err(format!("expected EnvPolicy::Cleared, got {other:?}")),
                }
            },
        )
        .then(
            "the returned archive payload matches the scripted bytes",
            |w, _| {
                ensure(
                    w.archive_bytes.as_deref() == Some(b"ustar-archive-payload".as_slice()),
                    format!("unexpected archive bytes: {:?}", w.archive_bytes),
                )
            },
        )
        .then(
            "the guard rejects the vacuous scan with a clear error message",
            |w, _| {
                let report = w.exec_report.as_ref().ok_or("missing report")?;
                ensure(
                    report.files_scanned == 0
                        && report.errors.iter().any(|e| e.contains("vacuous scan")),
                    format!("expected vacuous scan rejection, got {report:?}"),
                )
            },
        );

    verify(FEATURE, &steps).expect("forge_process_gen2.feature passes");
}
