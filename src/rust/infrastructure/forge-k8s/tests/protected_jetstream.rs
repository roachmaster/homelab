//! Protected-main broker proof. The fixture owns its listener, credentials and store.
//! Never connect this test to an existing broker.
use forge_clients::jetstream::{
    AcknowledgeClient, ConfigureRequest, JetStreamSession, PublishRequest, PullClient, PullRequest,
    SystemJetStream, Topology, WORKSPACE_STREAM,
};
use forge_core::io_client::IoClient;
use std::time::Duration;
#[path = "../../../tests/support/jetstream_server.rs"]
mod jetstream_server;
use jetstream_server::Broker;

#[test]
#[ignore = "dedicated disposable JetStream in protected main"]
fn published_workspace_wakes_fan_out_and_ack_independently() {
    let mut broker = Broker::start();
    let endpoint = broker.endpoint();
    let r = SystemJetStream
        .execute(ConfigureRequest {
            endpoint: endpoint.clone(),
            credentials: broker.credentials("admin"),
            topology: Topology {
                guardian_streams: false,
                task_max_bytes: 8 << 20,
                task_max_deliver: Some(2),
                task_max_age: Duration::from_secs(600),
                release_max_bytes: 8 << 20,
                release_max_age: Duration::from_secs(600),
                task_pools: vec!["grok-primary".into()],
                retire_empty_task_consumers: vec![],
                release_consumers: vec!["portal".into()],
                workspace_consumers: vec!["codex".into(), "grok".into()],
            },
        })
        .unwrap();
    assert_eq!(r.workspace_consumers, 2);
    let publisher = JetStreamSession::connect(
        &endpoint,
        broker.credentials("publisher"),
        "_INBOX.FORGE.PUBLISHER",
    )
    .unwrap();
    let publication=PublishRequest {stream:WORKSPACE_STREAM.into(),subject:"forge.workspaces.wake".into(),message_id:"ff9990ba-a143-4807-9fa3-c8c0302bc601".into(),
        payload:br#"{"schema_version":1,"kind":"workspace_wake","event_id":"ff9990ba-a143-4807-9fa3-c8c0302bc601","project":"homelab"}"#.to_vec()};
    let ack = publisher.execute(publication.clone()).unwrap();
    assert_eq!(ack.stream, WORKSPACE_STREAM);
    assert!(ack.sequence > 0);
    assert_eq!(publisher.execute(publication.clone()).unwrap(), ack);
    broker.pause();
    broker.resume();
    let endpoint = broker.endpoint();
    for agent in ["grok", "codex"] {
        let s = JetStreamSession::connect(
            &endpoint,
            broker.credentials(&format!("workspace-{agent}")),
            &format!("_INBOX.FORGE.WORKSPACE.{}", agent.to_uppercase()),
        )
        .unwrap();
        let other = if agent == "grok" { "codex" } else { "grok" };
        assert!(
            PullClient(&s)
                .execute(PullRequest {
                    stream: WORKSPACE_STREAM,
                    consumer: other.into(),
                    wait: Duration::from_millis(250)
                })
                .is_err(),
            "subscriber unexpectedly has access to a different agent's durable"
        );
        let pull = || {
            PullClient(&s)
                .execute(PullRequest {
                    stream: WORKSPACE_STREAM,
                    consumer: agent.into(),
                    wait: Duration::from_millis(250),
                })
                .unwrap()
        };
        let message = pull().expect("wakeup for each independent consumer");
        assert_eq!(message.payload(), publication.payload);
        assert_eq!(message.delivery_count().unwrap(), 1);
        let delivery = AcknowledgeClient {
            session: &s,
            delivery: &message,
        };
        if agent == "grok" {
            delivery.progress().unwrap();
            delivery.retry_after(Duration::from_millis(50)).unwrap();
            let retry = pull().expect("redelivery after bounded negative acknowledgment");
            assert_eq!(retry.payload(), publication.payload);
            assert_eq!(retry.delivery_count().unwrap(), 2);
            AcknowledgeClient {
                session: &s,
                delivery: &retry,
            }
            .execute(())
            .unwrap();
        } else {
            delivery.execute(()).unwrap();
        }
        assert!(pull().is_none(), "acknowledged delivery remained pending");
    }
}

#[test]
#[ignore = "dedicated disposable JetStream in protected main"]
fn exhausted_task_emits_a_durable_advisory_with_its_original_publisher_id() {
    use forge_clients::jetstream::{ADVISORY_CONSUMER, ADVISORY_STREAM, TASK_STREAM};
    let mut broker = Broker::start();
    let endpoint = broker.endpoint();
    let topology = |limit| Topology {
        guardian_streams: false,
        task_max_bytes: 8 << 20,
        task_max_deliver: limit,
        task_max_age: if limit.is_some() {
            Duration::from_secs(125)
        } else {
            Duration::ZERO
        },
        release_max_bytes: 8 << 20,
        release_max_age: Duration::from_secs(600),
        task_pools: vec!["grok-primary".into()],
        retire_empty_task_consumers: vec![],
        release_consumers: vec!["portal".into()],
        workspace_consumers: vec![],
    };
    let configure = |limit| {
        SystemJetStream
            .execute(ConfigureRequest {
                endpoint: endpoint.clone(),
                credentials: broker.credentials("admin"),
                topology: topology(limit),
            })
            .unwrap()
    };
    configure(None);
    let publisher = JetStreamSession::connect(
        &endpoint,
        broker.credentials("publisher"),
        "_INBOX.FORGE.PUBLISHER",
    )
    .unwrap();
    let worker = JetStreamSession::connect(
        &endpoint,
        broker.credentials("worker"),
        "_INBOX.FORGE.WORKER",
    )
    .unwrap();
    let id = "71b77c39-b535-41c0-94ea-0c77bb586800";
    let publish = publisher
        .execute(PublishRequest {
            stream: TASK_STREAM.into(),
            subject: "forge.tasks.dispatch.grok-primary".into(),
            message_id: id.into(),
            payload: b"invalid task body".to_vec(),
        })
        .unwrap();
    let pull = || {
        PullClient(&worker)
            .execute(PullRequest {
                stream: TASK_STREAM,
                consumer: "grok-primary".into(),
                wait: Duration::from_millis(500),
            })
            .unwrap()
    };
    let first = pull().unwrap();
    assert_eq!(first.delivery_count().unwrap(), 1);
    configure(Some(2));
    AcknowledgeClient {
        session: &worker,
        delivery: &first,
    }
    .retry_after(Duration::from_millis(25))
    .unwrap();
    let second = pull().unwrap();
    assert_eq!(
        second.delivery_count().unwrap(),
        2,
        "updating the existing consumer must preserve pending state"
    );
    AcknowledgeClient {
        session: &worker,
        delivery: &second,
    }
    .retry_after(Duration::from_millis(25))
    .unwrap();
    assert!(pull().is_none());
    let advisory = || {
        PullClient(&publisher)
            .execute(PullRequest {
                stream: ADVISORY_STREAM,
                consumer: ADVISORY_CONSUMER.into(),
                wait: Duration::from_secs(2),
            })
            .unwrap()
    };
    let first = advisory().unwrap();
    assert_eq!(
        first.subject(),
        "$JS.EVENT.ADVISORY.CONSUMER.MAX_DELIVERIES.FORGE_TASKS.grok-primary"
    );
    let body: serde_json::Value = serde_json::from_slice(first.payload()).unwrap();
    assert_eq!(body["stream_seq"], publish.sequence);
    assert_eq!(body["deliveries"], 2);
    assert_eq!(
        publisher
            .original_dispatch_id(&first, "grok-primary", publish.sequence)
            .unwrap()
            .as_deref(),
        Some(id)
    );
    AcknowledgeClient {
        session: &publisher,
        delivery: &first,
    }
    .retry_after(Duration::from_millis(25))
    .unwrap();
    let replay = advisory().unwrap();
    assert_eq!(replay.payload(), first.payload());
    AcknowledgeClient {
        session: &publisher,
        delivery: &replay,
    }
    .execute(())
    .unwrap();
    // Exhaustion leaves the original in the WorkQueue. Bounded broker retention
    // reclaims the bytes without any sequence-delete authority on the relay.
    // A pre-existing stream uses the server's 120-second deduplication window.
    // Preserve that setting during the one-time unlimited-to-bounded transition.
    let deadline = std::time::Instant::now() + Duration::from_secs(135);
    loop {
        if publisher
            .original_dispatch_id(&replay, "grok-primary", publish.sequence)
            .unwrap()
            .is_none()
        {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "exhausted task notification retained beyond MaxAge"
        );
        std::thread::sleep(Duration::from_millis(500));
    }
}

#[test]
#[ignore = "dedicated disposable JetStream in protected main"]
fn a_release_service_can_only_pull_and_settle_its_own_durable() {
    use forge_clients::jetstream::RELEASE_STREAM;
    let mut broker = Broker::start();
    let endpoint = broker.endpoint();
    SystemJetStream
        .execute(ConfigureRequest {
            endpoint: endpoint.clone(),
            credentials: broker.credentials("admin"),
            topology: Topology {
                guardian_streams: false,
                task_max_bytes: 8 << 20,
                task_max_deliver: None,
                task_max_age: Duration::from_secs(600),
                release_max_bytes: 8 << 20,
                release_max_age: Duration::from_secs(600),
                task_pools: vec!["codex-author".into()],
                retire_empty_task_consumers: vec![],
                release_consumers: vec!["portal".into(), "pg-proxy".into()],
                workspace_consumers: vec![],
            },
        })
        .unwrap();
    let publisher = JetStreamSession::connect(
        &endpoint,
        broker.credentials("publisher"),
        "_INBOX.FORGE.PUBLISHER",
    )
    .unwrap();
    let announcement=PublishRequest{stream:RELEASE_STREAM.into(),subject:"forge.releases.ready".into(),
        message_id:"4a2d8dd7-2be5-4b13-bc6e-6bdd34bc1c7b".into(),payload:br#"{"schema_version":1,"event_id":"4a2d8dd7-2be5-4b13-bc6e-6bdd34bc1c7b","kind":"release_ready","version":"release-1","roles":["portal","pg-proxy"]}"#.to_vec()};
    let first = publisher.execute(announcement.clone()).unwrap();
    assert_eq!(publisher.execute(announcement.clone()).unwrap(), first);
    for (role, other) in [("pg-proxy", "portal"), ("portal", "pg-proxy")] {
        let consumer = JetStreamSession::connect(
            &endpoint,
            broker.credentials(&format!("release-{role}")),
            &format!("_INBOX.FORGE.RELEASE.{}", role.to_ascii_uppercase()),
        )
        .unwrap();
        let pull = |target: &str| {
            PullClient(&consumer).execute(PullRequest {
                stream: RELEASE_STREAM,
                consumer: target.into(),
                wait: Duration::from_millis(250),
            })
        };
        assert!(pull(other).is_err(), "role may only access its own durable");
        assert!(
            consumer.execute(announcement.clone()).is_err(),
            "a subscriber cannot announce a release"
        );
        let delivery = pull(role).unwrap().expect("independent role delivery");
        assert_eq!(delivery.payload(), announcement.payload);
        assert_eq!(delivery.delivery_count().unwrap(), 1);
        let different_session = JetStreamSession::connect(
            &endpoint,
            broker.credentials(&format!("release-{other}")),
            &format!("_INBOX.FORGE.RELEASE.{}", other.to_ascii_uppercase()),
        )
        .unwrap();
        let unowned = AcknowledgeClient {
            session: &different_session,
            delivery: &delivery,
        };
        for denied in [
            unowned.progress(),
            unowned.retry_after(Duration::from_secs(1)),
            unowned.execute(()),
        ] {
            assert!(denied
                .unwrap_err()
                .to_string()
                .contains("different session"));
        }
        let ack = AcknowledgeClient {
            session: &consumer,
            delivery: &delivery,
        };
        if role == "pg-proxy" {
            ack.retry_after(Duration::from_millis(50)).unwrap();
        } else {
            ack.execute(()).unwrap();
            assert!(pull(role).unwrap().is_none());
        }
    }
    let proxy = JetStreamSession::connect(
        &endpoint,
        broker.credentials("release-pg-proxy"),
        "_INBOX.FORGE.RELEASE.PG-PROXY",
    )
    .unwrap();
    let redelivery = PullClient(&proxy)
        .execute(PullRequest {
            stream: RELEASE_STREAM,
            consumer: "pg-proxy".into(),
            wait: Duration::from_secs(1),
        })
        .unwrap()
        .expect("the proxy's failed rollout remains pending");
    assert_eq!(redelivery.delivery_count().unwrap(), 2);
    AcknowledgeClient {
        session: &proxy,
        delivery: &redelivery,
    }
    .execute(())
    .unwrap();
}

#[test]
#[ignore = "dedicated disposable JetStream in protected main"]
fn agent_publish_events_follow_scoped_durables_and_broker_source() {
    use forge_clients::jetstream::{guardian_pr_ready_subject, GUARDIAN_PR_READY_CONSUMER, GUARDIAN_STREAM};

    let mut broker = Broker::start();
    let endpoint = broker.endpoint();
    SystemJetStream
        .execute(ConfigureRequest {
            endpoint: endpoint.clone(),
            credentials: broker.credentials("admin"),
            topology: Topology {
                guardian_streams: true,
                task_max_bytes: 8 << 20,
                task_max_deliver: Some(2),
                task_max_age: Duration::from_secs(600),
                release_max_bytes: 8 << 20,
                release_max_age: Duration::from_secs(600),
                task_pools: vec!["codex-primary".into()],
                retire_empty_task_consumers: vec![],
                release_consumers: vec![],
                workspace_consumers: vec!["codex".into(), "grok".into()],
            },
        })
        .unwrap();

    let connect = |role: &str, inbox: &str| {
        JetStreamSession::connect(&endpoint, broker.credentials(role), inbox).unwrap()
    };
    let codex = connect("workspace-codex", "_INBOX.FORGE.WORKSPACE.CODEX");
    let guardian = connect("guardian", "_INBOX.FORGE.GUARDIAN");
    let relay = connect("publisher", "_INBOX.FORGE.PUBLISHER");
    let publish = |session: &JetStreamSession, stream: &str, subject: &str| {
        session.execute(PublishRequest {
            stream: stream.into(),
            subject: subject.into(),
            message_id: subject.into(),
            payload: subject.as_bytes().to_vec(),
        })
    };
    let pull = |session: &JetStreamSession, stream, consumer: &str| {
        PullClient(session).execute(PullRequest {
            stream,
            consumer: consumer.into(),
            wait: Duration::from_secs(2),
        })
    };

    for kind in ["pvc-ready", "pr-ready"] {
        let subject = format!("forge.workspaces.{kind}.grok");
        assert!(publish(&codex, WORKSPACE_STREAM, &subject).is_err());
    }
    assert!(pull(&codex, WORKSPACE_STREAM, "pvc-ready-grok").is_err());
    let pvc = "forge.workspaces.pvc-ready.codex";
    publish(&codex, WORKSPACE_STREAM, pvc).unwrap();
    let delivered = pull(&codex, WORKSPACE_STREAM, "pvc-ready-codex").unwrap().unwrap();
    assert_eq!(delivered.subject(), pvc);
    AcknowledgeClient { session: &codex, delivery: &delivered }.execute(()).unwrap();

    let transformed = guardian_pr_ready_subject("codex");
    assert!(publish(&relay, GUARDIAN_STREAM, &transformed).is_err());
    let pr = "forge.workspaces.pr-ready.codex";
    publish(&codex, WORKSPACE_STREAM, pr).unwrap();
    let delivered = pull(&guardian, GUARDIAN_STREAM, GUARDIAN_PR_READY_CONSUMER).unwrap().unwrap();
    assert_eq!(delivered.subject(), transformed);
    assert_eq!(delivered.payload(), pr.as_bytes());
    AcknowledgeClient { session: &guardian, delivery: &delivered }.execute(()).unwrap();
}
