use super::memory::{AckAction, ScriptedDeliverySpec, ScriptedJetStreamDriver};
use super::JetStreamDriver;
use crate::jetstream::{failed, PublishRequest};
use async_nats::jetstream::{
    consumer::{self, pull},
    stream, AckKind,
};
use std::sync::Arc;
use std::time::Duration;

#[test]
fn offline_scripted_jetstream_driver_exercises_all_driver_routes() {
    let drv = ScriptedJetStreamDriver::new();
    let stream_cfg = stream::Config {
        name: "FORGE_TASKS".to_string(),
        subjects: vec!["forge.tasks.*".to_string()],
        ..Default::default()
    };
    let created = drv.get_or_create_stream(stream_cfg.clone()).unwrap();
    assert_eq!(created.config.name, "FORGE_TASKS");
    drv.set_update_stream_preserve_created(false);
    let _ = drv.update_stream(stream_cfg).unwrap();
    let _ = drv.get_stream_info("FORGE_TASKS").unwrap();
    drv.check_connection().unwrap();
    drv.check_stream("FORGE_TASKS").unwrap();

    drv.seed_consumer("FORGE_TASKS", "worker-c", "forge.tasks.*", 3, 2);
    assert!(drv.has_consumer("FORGE_TASKS", "worker-c"));
    assert_eq!(drv.consumer_names("FORGE_TASKS").unwrap().len(), 1);
    let info = drv.consumer_info("FORGE_TASKS", "worker-c").unwrap();
    assert_eq!(info.num_pending, 2);

    let _ = drv
        .get_or_create_consumer(
            "FORGE_TASKS",
            "worker-2",
            pull::Config {
                durable_name: Some("worker-2".into()),
                filter_subject: "forge.tasks.*".into(),
                ..Default::default()
            },
        )
        .unwrap();
    let _ = drv
        .update_consumer(
            "FORGE_TASKS",
            consumer::Config {
                durable_name: Some("worker-2".into()),
                filter_subject: "forge.tasks.*".into(),
                ..Default::default()
            },
        )
        .unwrap();
    drv.delete_consumer("FORGE_TASKS", "worker-2").unwrap();

    drv.seed_raw_message(
        "FORGE_TASKS",
        7,
        2_000_000_000,
        "forge.tasks.work",
        Some("msg-7"),
    );
    let raw = drv.original_raw_message("FORGE_TASKS", 7).unwrap().unwrap();
    assert_eq!(raw.msg_id.as_deref(), Some("msg-7"));

    drv.push_pull(Ok(Some(ScriptedDeliverySpec::simple(
        "FORGE_TASKS",
        "worker-c",
        "forge.tasks.work",
        b"payload".to_vec(),
    ))));
    let session = Arc::new(());
    let delivery = drv
        .pull_one("FORGE_TASKS", "worker-c", Duration::from_secs(1), &session)
        .unwrap()
        .unwrap();
    assert_eq!(delivery.subject(), "forge.tasks.work");
    assert_eq!(delivery.payload(), b"payload");
    delivery.ops.ack_with(AckKind::Progress).unwrap();
    delivery
        .ops
        .ack_with(AckKind::Nak(Some(Duration::from_secs(2))))
        .unwrap();
    delivery.ops.double_ack().unwrap();
    assert!(!drv.ack_actions().is_empty());
    let _ = AckAction::Progress;
    assert_eq!(drv.pull_calls().len(), 1);

    let receipt = drv
        .publish(PublishRequest {
            stream: "FORGE_TASKS".into(),
            subject: "forge.tasks.work".into(),
            message_id: "m-1".into(),
            payload: b"hello".to_vec(),
        })
        .unwrap();
    assert_eq!(receipt.sequence, 1);
    assert_eq!(drv.published().len(), 1);

    // Fault toggles
    drv.set_connection_error(Some(failed("down")));
    assert!(drv.check_connection().is_err());
    drv.set_connection_error(None);
    drv.fail_stream_lookup("NO_STREAM", failed("missing"));
    assert!(drv.get_stream_info("NO_STREAM").is_err());
    drv.fail_consumer_lookup("FORGE_TASKS", "missing", failed("no"));
    assert!(drv.consumer_info("FORGE_TASKS", "missing").is_err());
    drv.fail_raw_lookup(Some(failed("raw")));
    assert!(drv.original_raw_message("FORGE_TASKS", 7).is_err());
    drv.set_publish_error(Some(failed("pub")));
    assert!(drv
        .publish(PublishRequest {
            stream: "FORGE_TASKS".into(),
            subject: "forge.tasks.work".into(),
            message_id: "m-2".into(),
            payload: vec![],
        })
        .is_err());
    let _ = AckKind::Progress;
}
