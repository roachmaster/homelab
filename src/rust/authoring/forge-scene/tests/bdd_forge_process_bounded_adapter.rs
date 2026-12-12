//! Layer 3 BDD scenario proving a ported bounded adapter (`forge_repo_tools::qa_driver`)
//! end to end over `forge_process::boot::register_with` and `MemoryProcessClient`.

use forge_clients::process::boot::memory::MemoryProcessClient;
use forge_clients::process::boot::{register_with, Config as ProcessConfig};
use forge_clients::process::{StdinPolicy, StdioPolicy, TeardownPolicy, TimeoutPolicy};
use forge_core::bootstrap::Registry;
use forge_core::provider::{Factory, InstanceProvider, Singleton};
use forge_repo_tools::ports::{QaDriverOutcome, QaDriverRequest};
use forge_repo_tools::qa_driver::{execute_with, GRACE_SECS, KILL_WAIT_SECS};
use forge_scene::bdd::{ensure, verify, Steps};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;

const FEATURE: &str = include_str!("../features/forge_process_bounded_adapter.feature");

#[derive(Default)]
struct World {
    double: Option<MemoryProcessClient>,
    client: Option<MemoryProcessClient>,
    outcomes: Vec<QaDriverOutcome>,
}

fn sample_qa_request() -> QaDriverRequest {
    QaDriverRequest {
        script: PathBuf::from(
            "/repo/src/rust/applications/forge-portal-web/tests/browser/journey.mjs",
        ),
        assets: PathBuf::from("/repo/assets"),
        agent: PathBuf::from("/repo/bin/forge-agent"),
        fixture: PathBuf::from("/repo/fixture"),
        browser_output: PathBuf::from("/tmp/qa-output"),
        env_overrides: BTreeMap::from([("FORGE_QA_HEADLESS".into(), "1".into())]),
        timeout_secs: 120,
    }
}

#[test]
fn forge_process_bounded_adapter_feature() {
    let steps = Steps::<World>::new()
        .given(
            "the process boot module can stage a memory process double for the ported QA driver",
            |w, _| {
                let cfg = ProcessConfig {
                    allow_unbounded: false,
                    max_capture_bytes: None,
                    max_timeout: Some(Duration::from_secs(600)),
                };
                let double = MemoryProcessClient::with_config(cfg.clone());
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
                    .map_err(|e| format!("acquire failed: {e}"))?;
                w.double = Some(double);
                w.client = Some(client.clone());
                Ok(())
            },
        )
        .given(
            "the memory double can return a clean exit status for the browser runner",
            |w, _| {
                let double = w.double.as_ref().ok_or("double not staged")?;
                double.push_exit(0, b"", b"");
                Ok(())
            },
        )
        .given(
            "the memory double can return confirmed and unconfirmed timeout cleanup results",
            |w, _| {
                let double = w.double.as_ref().ok_or("double not staged")?;
                double.push_timeout(Duration::from_secs(120), true);
                double.push_timeout(Duration::from_secs(120), false);
                Ok(())
            },
        )
        .when(
            "the ported QA driver runs a bounded browser suite request",
            |w, _| {
                let client = w.client.as_ref().ok_or("client not acquired")?;
                let outcome = execute_with(client, sample_qa_request())
                    .map_err(|e| format!("qa driver failed: {e}"))?;
                w.outcomes.push(outcome);
                Ok(())
            },
        )
        .when(
            "the ported QA driver runs two timed out browser suite requests",
            |w, _| {
                let client = w.client.as_ref().ok_or("client not acquired")?;
                let first = execute_with(client, sample_qa_request())
                    .map_err(|e| format!("first qa driver call failed: {e}"))?;
                let second = execute_with(client, sample_qa_request())
                    .map_err(|e| format!("second qa driver call failed: {e}"))?;
                w.outcomes.push(first);
                w.outcomes.push(second);
                Ok(())
            },
        )
        .then("the QA driver returns a passed outcome", |w, _| {
            ensure(
                w.outcomes == vec![QaDriverOutcome::Passed],
                format!("expected [Passed], got {:?}", w.outcomes),
            )
        })
        .then(
            "the recorded process request carries bounded timeout and process group teardown data without spawning kill",
            |w, _| {
                let double = w.double.as_ref().ok_or("double not staged")?;
                let recorded = double.recorded_requests();
                ensure(
                    recorded.len() == 1,
                    format!("expected exactly 1 recorded request, got {}", recorded.len()),
                )?;
                let req = &recorded[0];
                ensure(
                    req.argv.first().map(String::as_str) == Some("node"),
                    format!("expected argv[0]=node, got {:?}", req.argv),
                )?;
                ensure(
                    req.stdin == StdinPolicy::Null && req.stdio == StdioPolicy::Inherit,
                    format!("unexpected stdio/stdin policies: {:?} / {:?}", req.stdin, req.stdio),
                )?;
                ensure(
                    req.timeout == TimeoutPolicy::Bounded(Duration::from_secs(120)),
                    format!("expected 120s bounded timeout, got {:?}", req.timeout),
                )?;
                ensure(
                    req.teardown
                        == TeardownPolicy::ProcessGroup {
                            grace: Duration::from_secs(GRACE_SECS),
                            kill_wait: Duration::from_secs(KILL_WAIT_SECS),
                        },
                    format!("unexpected teardown policy: {:?}", req.teardown),
                )?;
                ensure(
                    recorded
                        .iter()
                        .all(|r| r.argv.first().map(String::as_str) != Some("kill")),
                    "unexpected auxiliary kill process recorded",
                )
            },
        )
        .then(
            "the first outcome reports driver deadline after confirmed group cleanup",
            |w, _| {
                ensure(
                    w.outcomes.first() == Some(&QaDriverOutcome::DriverDeadline),
                    format!("expected first outcome DriverDeadline, got {:?}", w.outcomes),
                )
            },
        )
        .then(
            "the second outcome reports unconfirmed cleanup status with zero host binaries launched",
            |w, _| {
                let double = w.double.as_ref().ok_or("double not staged")?;
                ensure(
                    w.outcomes.get(1) == Some(&QaDriverOutcome::DriverKilledCleanupUnconfirmed),
                    format!(
                        "expected second outcome DriverKilledCleanupUnconfirmed, got {:?}",
                        w.outcomes
                    ),
                )?;
                ensure(
                    double.recorded_requests().len() == 2 && double.remaining_responses() == 0,
                    "both requests should have been served purely from the memory double",
                )
            },
        );

    verify(FEATURE, &steps).expect("forge_process_bounded_adapter.feature passes");
}
