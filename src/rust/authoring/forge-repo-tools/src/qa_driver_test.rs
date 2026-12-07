use super::*;
use forge_clients::process::boot::memory::MemoryProcessClient;
use std::collections::BTreeMap;
use std::path::PathBuf;

fn sample_qa_request() -> QaDriverRequest {
    QaDriverRequest {
        script: PathBuf::from("/repo/journey.mjs"),
        assets: PathBuf::from("/repo/assets"),
        agent: PathBuf::from("/repo/agent"),
        fixture: PathBuf::from("/repo/fixture"),
        browser_output: PathBuf::from("/tmp/qa"),
        env_overrides: BTreeMap::from([("HEADLESS".into(), "1".into())]),
        timeout_secs: 120,
    }
}

#[test]
fn encodes_process_group_teardown_data_and_maps_all_outcomes() {
    let double = MemoryProcessClient::new();
    double.push_exit(0, b"", b"");
    double.push_exit(1, b"", b"");
    double.push_timeout(Duration::from_secs(120), true);
    double.push_timeout(Duration::from_secs(120), false);

    assert_eq!(
        execute_with(&double, sample_qa_request()).unwrap(),
        QaDriverOutcome::Passed
    );
    assert_eq!(
        execute_with(&double, sample_qa_request()).unwrap(),
        QaDriverOutcome::DriverFailed
    );
    assert_eq!(
        execute_with(&double, sample_qa_request()).unwrap(),
        QaDriverOutcome::DriverDeadline
    );
    assert_eq!(
        execute_with(&double, sample_qa_request()).unwrap(),
        QaDriverOutcome::DriverKilledCleanupUnconfirmed
    );

    let recorded = double.recorded_requests();
    assert_eq!(recorded.len(), 4);
    assert_eq!(
        recorded[0].argv,
        vec![
            "node",
            "/repo/journey.mjs",
            "/repo/assets",
            "/repo/agent",
            "/repo/fixture",
            "/tmp/qa",
        ]
    );
    assert_eq!(recorded[0].stdin, StdinPolicy::Null);
    assert_eq!(recorded[0].stdio, StdioPolicy::Inherit);
    assert_eq!(
        recorded[0].timeout,
        TimeoutPolicy::Bounded(Duration::from_secs(120))
    );
    assert_eq!(
        recorded[0].teardown,
        TeardownPolicy::ProcessGroup {
            grace: Duration::from_secs(GRACE_SECS),
            kill_wait: Duration::from_secs(KILL_WAIT_SECS),
        }
    );
}
