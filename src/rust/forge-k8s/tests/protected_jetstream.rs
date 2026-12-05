//! Protected-main broker proof. The fixture owns its listener, credentials and store.
//! Never connect this test to an existing broker.
use forge_clients::jetstream::{
    AcknowledgeClient, ConfigureRequest, Credentials, JetStreamSession, PublishRequest, PullClient,
    PullRequest, SystemJetStream, Topology, WORKSPACE_STREAM,
};
use forge_clients::process::{
    Config as ProcessConfig, EnvPolicy, ProcessHandle, ProcessService, ProcessSessionConfig,
    ProcessSessionOps, StreamSpawnRequest, SystemProcessClient, SystemProcessSession,
};
use forge_core::{io_client::IoClient, task::Task};
use forge_k8s::{
    config::K8sConfig,
    helm::{
        parse::parse_rendered_documents,
        tasks::{HelmTemplateInput, HelmTemplateTask},
    },
    port::CliHelmClient,
};
use std::{
    collections::BTreeMap,
    fs,
    net::SocketAddr,
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

struct Broker {
    dir: PathBuf,
    child: Option<Box<dyn ProcessHandle>>,
    passwords: BTreeMap<String, String>,
}
impl Drop for Broker {
    fn drop(&mut self) {
        let stopped = self.child.as_mut().is_none_or(|p| {
            p.terminate_and_reap(Duration::from_secs(2), Duration::from_secs(5))
                .unwrap_or(false)
        });
        if stopped {
            fs::remove_dir_all(&self.dir).expect("clean owned broker store");
        } else if !std::thread::panicking() {
            panic!("disposable JetStream stop is unconfirmed");
        }
    }
}
impl Broker {
    fn start() -> Self {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../..")
            .canonicalize()
            .unwrap();
        let mut helm = K8sConfig::default().helm;
        helm.chart_root = root.join("deploy/k8s/charts");
        helm.kubeconfig_path = None;
        let process = Arc::new(ProcessService::from_io(SystemProcessClient::new(
            ProcessConfig::default(),
        )));
        let result = HelmTemplateTask::new(helm.clone(), CliHelmClient::new(helm, process))
            .run(HelmTemplateInput {
                release: "forge-jetstream".into(),
                namespace: "cicd".into(),
                chart_dir: "forge-jetstream".into(),
                values_files: vec![
                    root.join("deploy/k8s/environments/mission-control/forge-jetstream.yaml")
                ],
                set_values: Default::default(),
                set_string_values: Default::default(),
            })
            .unwrap();
        let docs = parse_rendered_documents(&result.manifest_yaml).unwrap();
        let template = docs.iter().find(|d| d["kind"] == "ConfigMap").unwrap()["data"]
            ["nats-server.conf"]
            .as_str()
            .unwrap();
        let dir = std::env::temp_dir().join(format!(
            "forge-js-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
        let mut b = Self {
            dir,
            child: None,
            passwords: BTreeMap::new(),
        };
        let mut config = template
            .replace("0.0.0.0:4222", "127.0.0.1:-1")
            .replace("http: \"127.0.0.1:8222\"", "")
            .replace("\"/data/jetstream\"", "\"store\"");
        assert!(
            config.contains("listen: \"127.0.0.1:-1\"")
                && config.contains("store_dir: \"store\"")
                && !config.contains("0.0.0.0")
                && !config.contains("8222")
        );
        config.push_str("\nports_file_dir: \".\"\n");
        fs::write(b.dir.join("server.conf"), config).unwrap();
        let mut env = BTreeMap::new();
        for d in docs.iter().filter(|d| d["kind"] == "Secret") {
            let name = d["metadata"]["name"]
                .as_str()
                .unwrap()
                .strip_prefix("forge-jetstream-")
                .unwrap();
            // Rendering generates fresh random bytes; we use the printable encoding as this fixture's password.
            let password = d["data"]["password"].as_str().unwrap();
            b.passwords.insert(name.to_owned(), password.into());
            env.insert(
                format!(
                    "FORGE_JS_{}_PASSWORD",
                    name.replace('-', "_").to_ascii_uppercase()
                ),
                password.into(),
            );
        }
        b.child = Some(
            SystemProcessSession::new(ProcessSessionConfig)
                .spawn(StreamSpawnRequest {
                    argv: vec![
                        "/usr/local/bin/nats-server".into(),
                        "-c".into(),
                        "server.conf".into(),
                    ],
                    cwd: Some(b.dir.clone()),
                    env: EnvPolicy::Cleared {
                        retain: vec![],
                        set: env,
                    },
                    piped_stdin: false,
                    credentials: None,
                })
                .expect("protected runner requires the qualified nats-server binary"),
        );
        b
    }
    fn endpoint(&mut self) -> String {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            assert!(
                self.child.as_mut().unwrap().try_wait().unwrap().is_none(),
                "fixture broker exited before reporting an endpoint"
            );
            for file in fs::read_dir(&self.dir).unwrap().flatten() {
                if file.path().extension().is_some_and(|e| e == "ports") {
                    if let Ok(v) =
                        serde_json::from_slice::<serde_json::Value>(&fs::read(file.path()).unwrap())
                    {
                        let uri = v["nats"][0]
                            .as_str()
                            .expect("owned NATS listening endpoint");
                        let address: SocketAddr =
                            uri.strip_prefix("nats://").unwrap().parse().unwrap();
                        assert!(address.ip().is_loopback() && address.port() != 0);
                        return uri.to_owned();
                    }
                }
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for the owned broker listener"
            );
            std::thread::sleep(Duration::from_millis(25));
        }
    }
    fn credentials(&self, user: &str) -> Credentials {
        Credentials {
            username: user.into(),
            password: self.passwords[user].clone(),
        }
    }
}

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
