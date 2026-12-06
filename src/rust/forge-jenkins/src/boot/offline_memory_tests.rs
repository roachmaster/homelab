use super::{
    register as register_memory, FakeListener, FakeStore, MemoryJenkinsFs, MemorySeed,
    StubConnection, StubTransport,
};
use crate::api::{create_jenkins_service, decode, dispatch, JenkinsDestination};
use crate::boot::{DispatchIoRequest, JenkinsFsRequest};
use crate::config::parse_jenkins_config;
use crate::consumer::{
    default_handler_factories, HandlerError, JenkinsEventConsumer, JenkinsEventHandler,
    ObservationJenkinsHandler, StoreFactory,
};
use crate::events::{
    JenkinsBuildResult, JenkinsDeliveryRecord, JenkinsEventKind, JenkinsEventRecord,
};
use crate::store::JenkinsListener;
use forge_core::io_client::IoClient;
use serde_json::json;
use std::collections::BTreeMap;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

#[test]
fn offline_jenkins_memory_doubles_api_and_consumer_work() {
    let stub_t = StubTransport::default();
    let _ = stub_t.request_count();
    let stub_c = StubConnection::default();
    let _ = IoClient::execute(
        &stub_c,
        DispatchIoRequest {
            path: "/v1/dispatch".into(),
            body: b"{}".to_vec(),
            headers: vec![],
        },
    )
    .unwrap();
    assert_eq!(stub_c.post_count(), 1);
    let mfs = MemoryJenkinsFs::new();
    mfs.seed("/x", b"data");
    assert!(mfs.execute(JenkinsFsRequest::ReadFile("/x".into())).is_ok());
    assert!(mfs
        .execute(JenkinsFsRequest::ReadFile("/y".into()))
        .is_err());
    let mut fl = FakeListener { signaled: true };
    assert!(fl.wait_for_signal(0.1, None));
    let _ = register_memory(MemorySeed::default()).unwrap();

    let cfg = parse_jenkins_config(&json!({
        "owner": "leonardo",
        "allowed_projects": ["homelab"],
        "allowed_instances": {"ci-main": {"origin": "https://jenkins.example"}},
        "allowed_jobs": {"homelab": ["homelab-ci/main"]},
        "consumers": [{"name": "observation", "handler": "observation", "enabled": true}]
    }))
    .unwrap();

    let sf: StoreFactory = Arc::new(|| Box::new(FakeStore::new("leonardo")));
    let mut svc = create_jenkins_service(
        Some(cfg.clone()),
        sf,
        Some(default_handler_factories()),
        "w-1",
        false,
    )
    .unwrap()
    .unwrap();
    let emit_cmd = decode(
        JenkinsDestination::Emit,
        &json!({
            "project_alias": "homelab",
            "jenkins_instance": "ci-main",
            "job_name": "homelab-ci/main",
            "delivery_id": "deliv-2",
            "event_kind": "build_started",
            "occurred_at": "2026-12-05T12:00:00Z",
            "summary": "started",
            "build_number": 43
        }),
    )
    .unwrap();
    let list_cmd = decode(
        JenkinsDestination::List,
        &json!({"project_alias": "homelab", "limit": 10, "after_sequence": 0}),
    )
    .unwrap();
    let get_cmd = decode(
        JenkinsDestination::Get,
        &json!({"project_alias": "homelab", "event_id": "11111111-1111-4111-8111-111111111111"}),
    )
    .unwrap();
    let dlv_cmd = decode(
        JenkinsDestination::DeliveriesList,
        &json!({"project_alias": "homelab", "limit": 5, "after_sequence": 0}),
    )
    .unwrap();
    assert_eq!(
        dispatch(JenkinsDestination::Emit, "r1", emit_cmd, Some(&mut svc))
            .unwrap()
            .0,
        202
    );
    assert_eq!(
        dispatch(JenkinsDestination::List, "r2", list_cmd, Some(&mut svc))
            .unwrap()
            .0,
        200
    );
    assert!(dispatch(JenkinsDestination::Get, "r3", get_cmd, Some(&mut svc)).is_err());
    assert_eq!(
        dispatch(
            JenkinsDestination::DeliveriesList,
            "r4",
            dlv_cmd,
            Some(&mut svc)
        )
        .unwrap()
        .0,
        200
    );

    let mut store = FakeStore::default();
    let ev = JenkinsEventRecord {
        event_id: "11111111-1111-4111-8111-111111111111".into(),
        owner_id: "leonardo".into(),
        sequence: 1,
        project_alias: "homelab".into(),
        jenkins_instance: "ci-main".into(),
        job_name: "homelab-ci/main".into(),
        delivery_id: "deliv-1".into(),
        event_kind: JenkinsEventKind::BuildCompleted,
        occurred_at: "2026-12-05T12:00:00Z".into(),
        received_at: "2026-12-05T12:00:01Z".into(),
        summary: "ok".into(),
        payload_sha256: "a".repeat(64),
        build_number: Some(42),
        queue_id: None,
        commit_sha: Some("b".repeat(40)),
        branch: Some("main".into()),
        build_result: Some(JenkinsBuildResult::Success),
        stage_name: None,
        stage_status: None,
        duration_ms: Some(100),
        build_url: None,
        correlation_id: None,
        actor: None,
        backfilled: false,
        reconciled: false,
        completion_time_estimated: false,
        started_at: None,
        action_id: None,
        branch_scope: None,
    };
    let dlv = JenkinsDeliveryRecord {
        delivery_row_id: "22222222-2222-4222-8222-222222222222".into(),
        event_id: ev.event_id.clone(),
        owner_id: "leonardo".into(),
        project_alias: "homelab".into(),
        event_sequence: 1,
        consumer_name: "observation".into(),
        status: "leased".into(),
        attempt_count: 1,
        max_attempts: 5,
        next_attempt_at: "2026-12-05T12:00:02Z".into(),
        created_at: "2026-12-05T12:00:00Z".into(),
        updated_at: "2026-12-05T12:00:01Z".into(),
        worker_id: Some("w-1".into()),
        lease_token: Some("tok".into()),
        lease_expires_at: None,
        last_error: None,
        receipt_digest: None,
        consumed_at: None,
    };
    let mut handler = ObservationJenkinsHandler;
    let receipt = handler.handle(&mut store, &ev, &dlv).unwrap();
    assert_eq!(receipt.consumer_name, "observation");

    let mut handlers: BTreeMap<String, Box<dyn JenkinsEventHandler>> = BTreeMap::new();
    handlers.insert("observation".into(), Box::new(ObservationJenkinsHandler));
    let consumer = JenkinsEventConsumer::new(
        cfg,
        Box::new(FakeStore::default()),
        Arc::new(|| Box::new(FakeStore::default())),
        handlers,
        "w-1",
        Some(Arc::new(AtomicBool::new(true))),
        true,
    )
    .unwrap();
    assert_eq!(consumer.handler_names(), vec!["observation".to_string()]);
    let _ = HandlerError::Retryable("retry".into());
}
