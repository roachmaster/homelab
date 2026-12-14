//! Offline contract tests verifying `forge-k8s jetstream-configure` against the
//! checked-in Mission Control `forge-jetstream-streams.yaml` topology and a
//! live-shaped NATS 2.15 consumer fixture.

use forge_clients::fs::{FsConfig, FsService, SystemFsClient};
use forge_clients::jetstream::memory::ScriptedJetStreamDriver;
use forge_clients::jetstream::{
    ConfigureReport, ConfigureRequest, JetStreamError, JetStreamSession, ORCHESTRATOR_CONSUMER,
    ORCHESTRATOR_MAX_DELIVER, ORCHESTRATOR_STREAM, TASK_STREAM,
};
use forge_core::io_client::IoClient;
use forge_k8s::error::K8sError;
use forge_k8s::jetstream::{configure, Report};
use forge_k8s::port::{K3sRequest, K3sResponse};
use serde_json::json;
use std::fs;
use std::path::PathBuf;
use std::time::Duration;

fn repo_root() -> PathBuf {
    let raw = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../..");
    fs::canonicalize(&raw).expect("canonicalize repo root")
}

struct MockK3s;

impl IoClient for MockK3s {
    type Request = K3sRequest;
    type Response = K3sResponse;
    type Error = K8sError;

    fn execute(&self, request: K3sRequest) -> Result<K3sResponse, K8sError> {
        match request {
            K3sRequest::KubectlGet { .. } => Ok(K3sResponse {
                exit_code: 0,
                stdout: serde_json::to_vec(&json!({
                    "metadata": {
                        "name": "forge-jetstream",
                        "namespace": "cicd",
                        "annotations": { "meta.helm.sh/release-name": "forge-jetstream" }
                    },
                    "spec": {
                        "type": "ClusterIP",
                        "clusterIP": "10.43.4.9",
                        "selector": { "app.kubernetes.io/name": "forge-jetstream" },
                        "ports": [{ "port": 4222 }]
                    }
                }))
                .unwrap(),
                stderr: String::new(),
            }),
            K3sRequest::ReadJetStreamAdmin => Ok(K3sResponse {
                exit_code: 0,
                stdout: serde_json::to_vec(&json!({
                    "username": "admin",
                    "password": "a".repeat(48)
                }))
                .unwrap(),
                stderr: String::new(),
            }),
            other => Err(K8sError::Validation(format!(
                "unexpected k3s request: {other:?}"
            ))),
        }
    }
}

struct ScriptedBroker(JetStreamSession);

impl IoClient for ScriptedBroker {
    type Request = ConfigureRequest;
    type Response = ConfigureReport;
    type Error = JetStreamError;

    fn execute(&self, request: ConfigureRequest) -> Result<ConfigureReport, JetStreamError> {
        self.0.configure_topology(request.topology)
    }
}

#[test]
fn mission_control_jetstream_configure_accepts_live_shaped_task_consumers_and_is_idempotent() {
    let streams_path = repo_root()
        .join("src/resources/deploy/k8s/environments/mission-control/forge-jetstream-streams.yaml");
    let fs_svc = FsService::from_io(SystemFsClient::new(FsConfig::default()));
    let driver = ScriptedJetStreamDriver::new();

    // Seed live-shaped NATS 2.15 FORGE_TASKS consumers matching deployed cluster states:
    // - pre-existing finite max_deliver (e.g. 5) with server-populated ack_wait/max_waiting/name
    //   while forge-jetstream-streams.yaml declares task_max_deliver: null
    // - omitted max_deliver (deserialized by async-nats as 0, NATS unlimited)
    // - explicit unlimited max_deliver (-1)
    // - NATS 2.10+ filter_subjects array representation
    driver.seed_live_consumer(
        TASK_STREAM,
        "codex-primary",
        "forge.tasks.dispatch.codex-primary",
        false,
        5,
        0,
    );
    driver.seed_live_consumer(
        TASK_STREAM,
        "codex-author",
        "forge.tasks.dispatch.codex-author",
        false,
        0,
        0,
    );
    driver.seed_live_consumer(
        TASK_STREAM,
        "agy-primary",
        "forge.tasks.dispatch.agy-primary",
        true,
        -1,
        0,
    );
    // Live pre-upgrade FORGE_ORCHESTRATOR consumer starts at 0 (omitted unlimited)
    // and upgrades in place to ORCHESTRATOR_MAX_DELIVER (5), even when update_consumer
    // returns a stale response and confirmation requires a consumer_info read-back.
    driver.seed_live_consumer(
        ORCHESTRATOR_STREAM,
        ORCHESTRATOR_CONSUMER,
        "forge.orchestrator.restart.>",
        false,
        0,
        0,
    );
    driver.set_update_consumer_stale_response(true);

    let broker = ScriptedBroker(JetStreamSession::from_scripted(driver.clone()));
    let expected = Report {
        task_consumers: 8,
        release_consumers: 9,
        workspace_consumers: 4,
    };

    // First run against the live-shaped cluster exits clean.
    let first = configure(&fs_svc, &MockK3s, &broker, &streams_path)
        .expect("jetstream-configure must accept live-shaped FORGE_TASKS consumers");
    assert_eq!(first, expected);
    // Adopted finite bound is preserved (never loosened back to -1).
    assert_eq!(
        driver.consumer_max_deliver(TASK_STREAM, "codex-primary"),
        Some(5)
    );
    // Orchestrator consumer upgraded from -1 to ORCHESTRATOR_MAX_DELIVER (5).
    assert_eq!(
        driver.consumer_max_deliver(ORCHESTRATOR_STREAM, ORCHESTRATOR_CONSUMER),
        Some(ORCHESTRATOR_MAX_DELIVER)
    );

    // Second run is strictly idempotent.
    let second = configure(&fs_svc, &MockK3s, &broker, &streams_path)
        .expect("jetstream-configure must be idempotent on re-run");
    assert_eq!(second, expected);
    assert_eq!(
        driver.consumer_max_deliver(TASK_STREAM, "codex-primary"),
        Some(5)
    );
    assert_eq!(
        driver.consumer_max_deliver(ORCHESTRATOR_STREAM, ORCHESTRATOR_CONSUMER),
        Some(ORCHESTRATOR_MAX_DELIVER)
    );
}

#[test]
fn jetstream_configure_still_rejects_conflicting_explicit_finite_bounds_and_subject_drift() {
    let driver = ScriptedJetStreamDriver::new();
    let session = JetStreamSession::from_scripted(driver.clone());
    // Live consumer has finite max_deliver=3, while topology explicitly demands Some(5) -> drift error.
    driver.seed_consumer(
        TASK_STREAM,
        "codex-primary",
        "forge.tasks.dispatch.codex-primary",
        3,
        0,
    );
    let err = session
        .configure_topology(forge_clients::jetstream::Topology {
            guardian_streams: false,
            task_max_bytes: 1_048_576,
            task_max_deliver: Some(5),
            task_max_age: Duration::from_secs(600),
            release_max_bytes: 1_048_576,
            release_max_age: Duration::from_secs(3600),
            task_pools: vec!["codex-primary".into()],
            retire_empty_task_consumers: Vec::new(),
            release_consumers: vec!["portal".into()],
            workspace_consumers: Vec::new(),
        })
        .expect_err("conflicting explicit finite max_deliver must fail closed");
    assert!(
        err.to_string().contains("consumer delivery limit drift"),
        "unexpected error: {err}"
    );

    // Genuinely unconfirmed upgrade (even read-back fails to reflect desired) still fails closed.
    let unconfirmed_driver = ScriptedJetStreamDriver::new();
    let unconfirmed_session = JetStreamSession::from_scripted(unconfirmed_driver.clone());
    unconfirmed_driver.seed_live_consumer(
        TASK_STREAM,
        "codex-primary",
        "forge.tasks.dispatch.codex-primary",
        false,
        -1,
        0,
    );
    unconfirmed_driver.set_update_consumer_ignore_max_deliver(true);
    let unconfirmed_err = unconfirmed_session
        .configure_topology(forge_clients::jetstream::Topology {
            guardian_streams: false,
            task_max_bytes: 1_048_576,
            task_max_deliver: Some(5),
            task_max_age: Duration::from_secs(600),
            release_max_bytes: 1_048_576,
            release_max_age: Duration::from_secs(3600),
            task_pools: vec!["codex-primary".into()],
            retire_empty_task_consumers: Vec::new(),
            release_consumers: vec!["portal".into()],
            workspace_consumers: Vec::new(),
        })
        .expect_err("unpersisted max_deliver update must fail closed");
    assert!(
        unconfirmed_err
            .to_string()
            .contains("unconfirmed task delivery limit"),
        "unexpected error: {unconfirmed_err}"
    );
}
