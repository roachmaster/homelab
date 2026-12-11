use super::*;
use std::cell::Cell;

const EVENT: Uuid = Uuid::from_u128(0xdeadbeef_0000_4000_8000_000000000002);
const TASK: Uuid = Uuid::from_u128(0xdeadbeef_0000_4000_8000_000000000003);

fn event(kind: DeliveryKind) -> DeliveryEvent {
    DeliveryEvent {
        schema_version: DELIVERY_SCHEMA_VERSION,
        event_id: EVENT,
        kind,
    }
}

fn task_event() -> DeliveryEvent {
    event(DeliveryKind::TaskDispatch {
        task_id: TASK,
        profile: "pool.native-ci".into(),
    })
}

#[test]
fn task_events_require_an_exact_task_and_profile() {
    let valid = task_event();
    assert_eq!(valid.subject(), "forge.tasks.dispatch.pool.native-ci");
    assert_eq!(
        DeliveryEvent::from_payload(&valid.to_payload().unwrap()),
        Ok(valid.clone())
    );
    for profile in [
        "",
        "pool..ci",
        "pool.>",
        "pool.*",
        "pool/ci",
        &"a".repeat(65),
    ] {
        let malformed = event(DeliveryKind::TaskDispatch {
            task_id: TASK,
            profile: profile.into(),
        });
        assert_eq!(
            malformed.to_payload(),
            Err(DeliveryError::InvalidEvent("invalid task or profile")),
            "{profile}"
        );
    }
    let nil_task = event(DeliveryKind::TaskDispatch {
        task_id: Uuid::nil(),
        profile: "native-ci".into(),
    });
    assert_eq!(
        nil_task.validate(),
        Err(DeliveryError::InvalidEvent("invalid task or profile"))
    );
    assert_eq!(
        DeliveryEvent {
            event_id: Uuid::nil(),
            ..valid
        }
        .validate(),
        Err(DeliveryError::InvalidEvent(
            "invalid version or event identity"
        ))
    );
}

#[test]
fn release_events_require_bounded_distinct_roles() {
    let release = |version: &str, roles: Vec<String>| {
        event(DeliveryKind::ReleaseReady {
            version: version.into(),
            roles,
        })
    };
    let valid = release(
        "2026.12.02",
        (0..64).map(|role| format!("service-{role}")).collect(),
    );
    assert_eq!(valid.subject(), "forge.releases.ready");
    assert_eq!(valid.stream(), RELEASE_STREAM);
    assert_eq!(
        DeliveryEvent::from_payload(&valid.to_payload().unwrap()),
        Ok(valid)
    );
    for malformed in [
        release("../2026.12.02", vec!["portal".into()]),
        release(&"a".repeat(129), vec!["portal".into()]),
        release("2026.12.02", vec![]),
        release(
            "2026.12.02",
            (0..65).map(|role| format!("service-{role}")).collect(),
        ),
    ] {
        assert_eq!(
            malformed.validate(),
            Err(DeliveryError::InvalidEvent("invalid release or role count"))
        );
    }
    for roles in [
        vec!["portal".into(), "portal".into()],
        vec!["portal.*".into()],
    ] {
        assert_eq!(
            release("2026.12.02", roles).validate(),
            Err(DeliveryError::InvalidEvent(
                "invalid or duplicate release role"
            ))
        );
    }
}

#[test]
fn wire_decoding_rejects_noncanonical_identifiers_and_wrong_shapes() {
    let encoded = task_event().to_payload().unwrap();
    let original: Value = serde_json::from_slice(&encoded).unwrap();
    for (field, replacement) in [
        ("event_id", json!(EVENT.to_string().to_uppercase())),
        ("task_id", json!(TASK.simple().to_string())),
        ("schema_version", json!(65536)),
        ("kind", json!("unsupported")),
        ("profile", json!(false)),
        ("additional", json!("unexpected")),
    ] {
        let mut malformed = original.clone();
        malformed[field] = replacement;
        assert_eq!(
            DeliveryEvent::from_payload(&serde_json::to_vec(&malformed).unwrap()),
            Err(DeliveryError::InvalidEvent("invalid event payload")),
            "{field}"
        );
    }
    for malformed in [vec![b' '; MAX_PAYLOAD_BYTES + 1], vec![255]] {
        assert_eq!(
            DeliveryEvent::from_payload(&malformed),
            Err(DeliveryError::InvalidEvent("invalid event payload"))
        );
    }
}

struct PendingStore {
    seen_limit: Cell<Option<usize>>,
    response: OutboxResponse,
}

impl IoClient for PendingStore {
    type Request = OutboxRequest;
    type Response = OutboxResponse;
    type Error = DeliveryError;

    fn execute(&self, request: OutboxRequest) -> Result<OutboxResponse, DeliveryError> {
        let OutboxRequest::Pending { limit } = request else {
            panic!("rejected or empty batches must never be confirmed");
        };
        assert!(
            self.seen_limit.replace(Some(limit)).is_none(),
            "read pending twice"
        );
        Ok(self.response.clone())
    }
}

struct NoPublish;

impl IoClient for NoPublish {
    type Request = DeliveryEvent;
    type Response = PublishReceipt;
    type Error = DeliveryError;

    fn execute(&self, _: DeliveryEvent) -> Result<PublishReceipt, DeliveryError> {
        panic!("rejected or empty batches must never reach the publisher");
    }
}

#[test]
fn relay_enforces_batch_size_before_publishing() {
    let cases = [
        (
            0,
            OutboxResponse::Pending(vec![]),
            None,
            Err(DeliveryError::Contract("invalid outbox batch size")),
        ),
        (
            MAX_BATCH + 1,
            OutboxResponse::Pending(vec![]),
            None,
            Err(DeliveryError::Contract("invalid outbox batch size")),
        ),
        (
            1,
            OutboxResponse::Pending(vec![task_event(), task_event()]),
            Some(1),
            Err(DeliveryError::Contract(
                "store exceeded the outbox batch size",
            )),
        ),
        (
            1,
            OutboxResponse::Confirmed,
            Some(1),
            Err(DeliveryError::Contract("expected a pending batch")),
        ),
        (
            MAX_BATCH,
            OutboxResponse::Pending(vec![]),
            Some(MAX_BATCH),
            Ok(0),
        ),
    ];
    for (limit, response, seen_limit, result) in cases {
        let relay = OutboxRelay::new(
            PendingStore {
                seen_limit: Cell::default(),
                response,
            },
            NoPublish,
        );
        assert_eq!(relay.run_once(limit), result, "limit {limit}");
        assert_eq!(relay.store.seen_limit.get(), seen_limit, "limit {limit}");
    }
}

#[test]
fn service_restart_request_events_round_trip_and_reject_malformed_shapes() {
    let valid = event(DeliveryKind::ServiceRestartRequest(
        ServiceRestartRequestEvent {
            service_role: "pg-proxy".into(),
            namespace: "database".into(),
            deployment: "forge-pg-proxy".into(),
            from_version: Some("000147-11111111".into()),
            target_version: "000148-ee58a139".into(),
            promotion_seq: 148,
            abi_epoch: 12,
            staged_manifest_sha256: "a".repeat(64),
            coupled_roles: vec![vec!["pg-proxy".into(), "event-relay".into()]],
        },
    ));
    assert_eq!(valid.stream(), ORCHESTRATOR_STREAM);
    assert_eq!(valid.subject(), "forge.orchestrator.restart.pg-proxy");
    let wire = valid.to_payload().unwrap();
    assert_eq!(DeliveryEvent::from_payload(&wire), Ok(valid));

    let initial = event(DeliveryKind::ServiceRestartRequest(
        ServiceRestartRequestEvent {
            service_role: "branch-guardian".into(),
            namespace: "cicd".into(),
            deployment: "forge-branch-guardian".into(),
            from_version: None,
            target_version: "000001-aaaaaaaa".into(),
            promotion_seq: 1,
            abi_epoch: 1,
            staged_manifest_sha256: "b".repeat(64),
            coupled_roles: Vec::new(),
        },
    ));
    assert_eq!(
        DeliveryEvent::from_payload(&initial.to_payload().unwrap()),
        Ok(initial)
    );

    let same_version = event(DeliveryKind::ServiceRestartRequest(
        ServiceRestartRequestEvent {
            service_role: "portal".into(),
            namespace: "mission-control".into(),
            deployment: "forge-portal".into(),
            from_version: Some("000148-ee58a139".into()),
            target_version: "000148-ee58a139".into(),
            promotion_seq: 148,
            abi_epoch: 12,
            staged_manifest_sha256: "a".repeat(64),
            coupled_roles: Vec::new(),
        },
    ));
    assert_eq!(
        same_version.validate(),
        Err(DeliveryError::InvalidEvent(
            "invalid service restart request event"
        ))
    );

    let mismatched_seq = event(DeliveryKind::ServiceRestartRequest(
        ServiceRestartRequestEvent {
            service_role: "portal".into(),
            namespace: "mission-control".into(),
            deployment: "forge-portal".into(),
            from_version: Some("000147-11111111".into()),
            target_version: "000148-ee58a139".into(),
            promotion_seq: 147,
            abi_epoch: 12,
            staged_manifest_sha256: "a".repeat(64),
            coupled_roles: Vec::new(),
        },
    ));
    assert_eq!(
        mismatched_seq.validate(),
        Err(DeliveryError::InvalidEvent(
            "invalid service restart request event"
        ))
    );

    let bad_coupling = event(DeliveryKind::ServiceRestartRequest(
        ServiceRestartRequestEvent {
            service_role: "portal".into(),
            namespace: "mission-control".into(),
            deployment: "forge-portal".into(),
            from_version: Some("000147-11111111".into()),
            target_version: "000148-ee58a139".into(),
            promotion_seq: 148,
            abi_epoch: 12,
            staged_manifest_sha256: "a".repeat(64),
            coupled_roles: vec![vec!["portal".into()]],
        },
    ));
    assert_eq!(
        bad_coupling.validate(),
        Err(DeliveryError::InvalidEvent(
            "invalid service restart request event"
        ))
    );
}
