//! Bounded, synchronous JetStream adapter for Forge IoClient consumers.

use async_nats::jetstream::{
    consumer::{pull, AckPolicy, DeliverPolicy, FromConsumer},
    message::PublishMessage,
    stream::{self, DiscardPolicy, RetentionPolicy, StorageType},
    AckKind, Context, Message,
};
use forge_core::io_client::IoClient;
use futures_util::StreamExt;
use std::{fmt, sync::Arc, time::Duration};
use tokio::runtime::{Builder, Runtime};

pub const TASK_STREAM: &str = "FORGE_TASKS";
pub const RELEASE_STREAM: &str = "FORGE_RELEASES";
pub const ADVISORY_STREAM: &str = "FORGE_TASK_ADVISORIES";
pub const ADVISORY_CONSUMER: &str = "forge-relay";
const MAX_DELIVERY_SUBJECT: &str = "$JS.EVENT.ADVISORY.CONSUMER.MAX_DELIVERIES.FORGE_TASKS.*";
const TASK_ROOT: &str = "forge.tasks.dispatch";
pub const WORKSPACE_STREAM: &str = "FORGE_WORKSPACES";
const WORKSPACE_SUBJECT: &str = "forge.workspaces.wake";
const RELEASE_SUBJECT: &str = "forge.releases.ready";
const TIMEOUT: Duration = Duration::from_secs(5);

pub struct Credentials {
    pub username: String,
    pub password: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Topology {
    pub task_max_bytes: i64,
    pub task_max_deliver: Option<i64>,
    pub task_max_age: Duration,
    pub release_max_bytes: i64,
    pub release_max_age: Duration,
    pub task_pools: Vec<String>,
    pub retire_empty_task_consumers: Vec<String>,
    pub release_consumers: Vec<String>,
    pub workspace_consumers: Vec<String>,
}

pub struct ConfigureRequest {
    pub endpoint: String,
    pub credentials: Credentials,
    pub topology: Topology,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfigureReport {
    pub task_consumers: usize,
    pub release_consumers: usize,
    pub workspace_consumers: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PublishRequest {
    pub stream: String,
    pub subject: String,
    pub message_id: String,
    pub payload: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PublishReceipt {
    pub stream: String,
    pub sequence: u64,
}

pub struct PullRequest {
    pub stream: &'static str,
    pub consumer: String,
    pub wait: Duration,
}

/// A delivery remains unacknowledged unless its consumer explicitly executes the ack port.
pub struct Delivery {
    message: Message,
    ack_wait: Duration,
    session_identity: Arc<()>,
}

impl Delivery {
    /// Actual consumer policy from the broker, including existing durable consumers.
    pub fn ack_wait(&self) -> Duration {
        self.ack_wait
    }

    pub fn delivery_count(&self) -> Result<i64, JetStreamError> {
        self.message
            .info()
            .map(|info| info.delivered)
            .map_err(|_| failed("delivery metadata"))
    }

    pub fn payload(&self) -> &[u8] {
        &self.message.payload
    }

    pub fn subject(&self) -> &str {
        self.message.subject.as_ref()
    }
}

pub struct PullClient<'a>(pub &'a JetStreamSession);

impl IoClient for PullClient<'_> {
    type Request = PullRequest;
    type Response = Option<Delivery>;
    type Error = JetStreamError;

    fn execute(&self, request: PullRequest) -> Result<Self::Response, Self::Error> {
        if !matches!(
            request.stream,
            TASK_STREAM | RELEASE_STREAM | WORKSPACE_STREAM | ADVISORY_STREAM
        ) || request.wait.is_zero()
            || request.wait > TIMEOUT
        {
            return Err(failed("invalid pull request"));
        }
        self.0.runtime.block_on(async {
            let stream = self
                .0
                .context
                .get_stream(request.stream)
                .await
                .map_err(|_| failed("stream lookup"))?;
            let consumer = stream
                .get_consumer::<pull::Config>(&request.consumer)
                .await
                .map_err(|_| failed("consumer lookup"))?;
            let ack_wait = consumer.cached_info().config.ack_wait;
            let mut batch = consumer
                .batch()
                .max_messages(1)
                .expires(request.wait)
                .messages()
                .await
                .map_err(|_| failed("pull"))?;
            match tokio::time::timeout(request.wait + Duration::from_secs(1), batch.next()).await {
                Ok(Some(Ok(message))) => Ok(Some(Delivery {
                    message,
                    ack_wait,
                    session_identity: self.0.identity.clone(),
                })),
                Ok(None) => Ok(None),
                _ => Err(failed("delivery")),
            }
        })
    }
}

pub struct AcknowledgeClient<'a> {
    pub session: &'a JetStreamSession,
    pub delivery: &'a Delivery,
}

impl AcknowledgeClient<'_> {
    pub fn progress(&self) -> Result<(), JetStreamError> {
        self.advise(AckKind::Progress)
    }
    pub fn retry_after(&self, delay: Duration) -> Result<(), JetStreamError> {
        if delay.is_zero() || delay > Duration::from_secs(30) {
            return Err(failed("invalid redelivery delay"));
        }
        self.advise(AckKind::Nak(Some(delay)))
    }
    fn advise(&self, kind: AckKind) -> Result<(), JetStreamError> {
        self.session.ensure_delivery_owner(self.delivery)?;
        self.session.runtime.block_on(async {
            tokio::time::timeout(TIMEOUT, self.delivery.message.ack_with(kind))
                .await
                .map_err(|_| failed("delivery advisory timeout"))?
                .map_err(|_| failed("delivery advisory"))
        })
    }
}

impl IoClient for AcknowledgeClient<'_> {
    type Request = ();
    type Response = ();
    type Error = JetStreamError;

    fn execute(&self, (): ()) -> Result<(), JetStreamError> {
        self.session.ensure_delivery_owner(self.delivery)?;
        self.session.runtime.block_on(async {
            tokio::time::timeout(TIMEOUT, self.delivery.message.double_ack())
                .await
                .map_err(|_| failed("acknowledgment timeout"))?
                .map_err(|_| failed("delivery acknowledgment"))
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JetStreamError(String);

impl fmt::Display for JetStreamError {
    fn fmt(&self, output: &mut fmt::Formatter<'_>) -> fmt::Result {
        output.write_str(&self.0)
    }
}

impl std::error::Error for JetStreamError {}

fn failed(operation: &str) -> JetStreamError {
    JetStreamError(format!("JetStream {operation} failed"))
}

pub struct JetStreamSession {
    identity: Arc<()>,
    runtime: Runtime,
    context: Context,
}

impl JetStreamSession {
    pub fn connect(
        endpoint: &str,
        credentials: Credentials,
        inbox_prefix: &str,
    ) -> Result<Self, JetStreamError> {
        let runtime = Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .map_err(|_| failed("runtime startup"))?;
        let client = runtime
            .block_on(async {
                tokio::time::timeout(
                    TIMEOUT,
                    async_nats::ConnectOptions::new()
                        .user_and_password(credentials.username, credentials.password)
                        .custom_inbox_prefix(inbox_prefix)
                        .connection_timeout(TIMEOUT)
                        .connect(endpoint),
                )
                .await
            })
            .map_err(|_| failed("connection timeout"))?
            .map_err(|_| failed("authentication or connection"))?;
        let context = runtime.block_on(async {
            let mut context = async_nats::jetstream::new(client);
            context.set_timeout(TIMEOUT);
            context
        });
        Ok(Self {
            identity: Arc::new(()),
            runtime,
            context,
        })
    }

    // A NATS message retains the authenticated connection used to pull it.
    fn ensure_delivery_owner(&self, delivery: &Delivery) -> Result<(), JetStreamError> {
        if Arc::ptr_eq(&self.identity, &delivery.session_identity) {
            Ok(())
        } else {
            Err(failed("delivery belongs to a different session"))
        }
    }

    /// Look up only a dispatch from this advisory's original stream generation.
    /// Corrupt dispatch bodies are still attributable through the bound publisher header.
    pub fn original_dispatch_id(
        &self,
        advisory: &Delivery,
        pool: &str,
        sequence: u64,
    ) -> Result<Option<String>, JetStreamError> {
        self.ensure_delivery_owner(advisory)?;
        let metadata = advisory
            .message
            .info()
            .map_err(|_| failed("advisory metadata"))?;
        if metadata.stream != ADVISORY_STREAM
            || metadata.consumer != ADVISORY_CONSUMER
            || sequence == 0
        {
            return Err(failed("unexpected advisory route"));
        }
        self.runtime.block_on(async {
            let stream = self
                .context
                .get_stream_no_info(TASK_STREAM)
                .await
                .map_err(|_| failed("task stream lookup"))?;
            match stream.get_raw_message(sequence).await {
                Ok(m)
                    if m.sequence == sequence
                        && m.time <= metadata.published
                        && m.subject.as_str() == format!("{TASK_ROOT}.{pool}") =>
                {
                    Ok(m.headers.get("Nats-Msg-Id").map(ToString::to_string))
                }
                Ok(_) => Ok(None),
                Err(e) if matches!(e.kind(), stream::RawMessageErrorKind::NoMessageFound) => {
                    Ok(None)
                }
                Err(_) => Err(failed("original task lookup")),
            }
        })
    }

    pub fn check_connection(&self) -> Result<(), JetStreamError> {
        self.runtime
            .block_on(async { tokio::time::timeout(TIMEOUT, self.context.client().flush()).await })
            .map_err(|_| failed("connection check timeout"))?
            .map_err(|_| failed("connection check"))
    }

    pub fn check_streams(&self) -> Result<(), JetStreamError> {
        self.runtime.block_on(async {
            for name in [TASK_STREAM, RELEASE_STREAM] {
                self.context
                    .get_stream(name)
                    .await
                    .map_err(|_| failed(&format!("stream readiness for {name}")))?;
            }
            Ok(())
        })
    }

    fn configure(&self, topology: Topology) -> Result<ConfigureReport, JetStreamError> {
        if topology
            .task_max_deliver
            .is_some_and(|limit| !(2..=100).contains(&limit))
            || topology.task_max_deliver.is_some() && topology.task_max_age.is_zero()
        {
            return Err(failed("finite redelivery requires bounded task retention"));
        }
        self.runtime.block_on(async {
            let task_config = stream::Config {
                name: TASK_STREAM.into(),
                subjects: vec![format!("{TASK_ROOT}.>")],
                retention: RetentionPolicy::WorkQueue,
                discard: DiscardPolicy::New,
                max_bytes: topology.task_max_bytes,
                max_age: topology.task_max_age,
                ..stream_defaults()
            };
            let release_config = stream::Config {
                name: RELEASE_STREAM.into(),
                subjects: vec![RELEASE_SUBJECT.into()],
                retention: RetentionPolicy::Limits,
                discard: DiscardPolicy::Old,
                max_bytes: topology.release_max_bytes,
                max_age: topology.release_max_age,
                ..stream_defaults()
            };
            // Establish durable capture before changing any live consumer's redelivery limit.
            let diagnostics = ensure_stream(
                &self.context,
                stream::Config {
                    name: ADVISORY_STREAM.into(),
                    subjects: vec![MAX_DELIVERY_SUBJECT.into()],
                    retention: RetentionPolicy::WorkQueue,
                    discard: DiscardPolicy::New,
                    max_bytes: topology.release_max_bytes,
                    ..stream_defaults()
                },
            )
            .await?;
            ensure_consumer(&diagnostics, ADVISORY_CONSUMER, MAX_DELIVERY_SUBJECT, None).await?;
            let tasks = ensure_stream(&self.context, task_config).await?;
            let workspaces = stream::Config {
                name: WORKSPACE_STREAM.into(),
                subjects: vec![WORKSPACE_SUBJECT.into()],
                ..release_config.clone()
            };
            let releases = ensure_stream(&self.context, release_config).await?;
            if !topology.workspace_consumers.is_empty() {
                let wakes = ensure_stream(&self.context, workspaces).await?;
                for proxy in &topology.workspace_consumers {
                    ensure_consumer(&wakes, proxy, WORKSPACE_SUBJECT, None).await?;
                }
            }
            for pool in &topology.task_pools {
                ensure_consumer(
                    &tasks,
                    pool,
                    &format!("{TASK_ROOT}.{pool}"),
                    topology.task_max_deliver,
                )
                .await?;
            }
            for service in &topology.release_consumers {
                ensure_consumer(&releases, service, RELEASE_SUBJECT, None).await?;
            }
            retire_empty_consumers(&tasks, &topology.retire_empty_task_consumers).await?;
            Ok(ConfigureReport {
                task_consumers: topology.task_pools.len(),
                release_consumers: topology.release_consumers.len(),
                workspace_consumers: topology.workspace_consumers.len(),
            })
        })
    }
}

async fn retire_empty_consumers(
    stream: &stream::Stream,
    targets: &[String],
) -> Result<(), JetStreamError> {
    if targets.is_empty() {
        return Ok(());
    }
    let mut names = stream.consumer_names();
    while let Some(name) = names.next().await {
        let name = name.map_err(|_| failed("consumer inventory"))?;
        if !targets.contains(&name) {
            continue;
        }
        let consumer = stream
            .get_consumer::<pull::Config>(&name)
            .await
            .map_err(|_| failed(&format!("retiring consumer {name}")))?;
        let info = consumer.cached_info();
        if info.num_pending != 0 || info.num_ack_pending != 0 || info.num_waiting != 0 {
            return Err(JetStreamError(format!(
                "JetStream consumer {name} is not empty"
            )));
        }
        stream
            .delete_consumer(&name)
            .await
            .map_err(|_| failed(&format!("retiring consumer {name}")))?;
    }
    Ok(())
}

fn stream_defaults() -> stream::Config {
    stream::Config {
        storage: StorageType::File,
        num_replicas: 1,
        max_messages: -1,
        max_message_size: 32 * 1024,
        ..Default::default()
    }
}

async fn ensure_stream(
    context: &Context,
    desired: stream::Config,
) -> Result<stream::Stream, JetStreamError> {
    let stream = context
        .get_or_create_stream(desired.clone())
        .await
        .map_err(|_| failed(&format!("stream {}", desired.name)))?;
    let actual = &stream.cached_info().config;
    if actual.subjects != desired.subjects
        || actual.retention != desired.retention
        || actual.discard != desired.discard
        || actual.storage != desired.storage
        || actual.num_replicas != desired.num_replicas
        || actual.max_messages != desired.max_messages
        || actual.max_bytes != desired.max_bytes
        || actual.max_message_size != desired.max_message_size
    {
        return Err(JetStreamError(format!(
            "JetStream stream {} differs from its declaration",
            desired.name
        )));
    }
    if actual.max_age != desired.max_age {
        if desired.name != TASK_STREAM
            || !actual.max_age.is_zero()
            || desired.max_age.is_zero()
            || desired.max_age < actual.duplicate_window
        {
            return Err(failed("stream retention differs from its declaration"));
        }
        // This is an explicit, one-time retention transition for disposable task
        // notifications. Copy the current config so unowned settings survive.
        let created = stream.cached_info().created;
        let mut config = actual.clone();
        config.max_age = desired.max_age;
        let installed = context
            .update_stream(config)
            .await
            .map_err(|_| failed("updating task notification retention"))?;
        let refreshed = context
            .get_stream(TASK_STREAM)
            .await
            .map_err(|_| failed("reading installed task retention"))?;
        if installed.created != created
            || refreshed.cached_info().created != created
            || refreshed.cached_info().config.max_age != desired.max_age
        {
            return Err(failed("task retention update did not preserve the stream"));
        }
        return Ok(refreshed);
    }
    Ok(stream)
}

async fn ensure_consumer(
    stream: &stream::Stream,
    name: &str,
    subject: &str,
    max_deliver: Option<i64>,
) -> Result<(), JetStreamError> {
    let consumer = stream
        .get_or_create_consumer(
            name,
            pull::Config {
                durable_name: Some(name.into()),
                filter_subject: subject.into(),
                ack_policy: AckPolicy::Explicit,
                deliver_policy: DeliverPolicy::All,
                max_deliver: max_deliver.unwrap_or(-1),
                max_ack_pending: 32,
                ..Default::default()
            },
        )
        .await
        .map_err(|_| failed(&format!("consumer {name}")))?;
    let actual = &consumer.cached_info().config;
    if actual.filter_subject != subject
        || actual.ack_policy != AckPolicy::Explicit
        || actual.deliver_policy != DeliverPolicy::All
        || actual.max_ack_pending != 32
    {
        return Err(JetStreamError(format!(
            "JetStream consumer {name} differs from its declaration"
        )));
    }
    let desired = max_deliver.unwrap_or(-1);
    if actual.max_deliver != desired {
        if max_deliver.is_none() || actual.max_deliver != -1 {
            return Err(failed("consumer delivery limit drift"));
        }
        // Keep the durable, its offsets, ack_wait and every unrelated server setting.
        let mut config = pull::Config::try_from_consumer_config(actual.clone())
            .map_err(|_| failed("existing pull configuration"))?;
        config.max_deliver = desired;
        let updated = stream
            .update_consumer(config)
            .await
            .map_err(|_| failed("update task delivery limit"))?;
        if updated.cached_info().config.max_deliver != desired {
            return Err(failed("unconfirmed task delivery limit"));
        }
    }
    Ok(())
}

impl IoClient for JetStreamSession {
    type Request = PublishRequest;
    type Response = PublishReceipt;
    type Error = JetStreamError;

    fn execute(&self, request: PublishRequest) -> Result<PublishReceipt, JetStreamError> {
        self.runtime.block_on(async {
            let ack = self
                .context
                .send_publish(
                    request.subject,
                    PublishMessage::build()
                        .payload(request.payload.into())
                        .message_id(request.message_id)
                        .expected_stream(request.stream),
                )
                .await
                .map_err(|_| failed("publication"))?
                .await
                .map_err(|_| failed("publish acknowledgment"))?;
            Ok(PublishReceipt {
                stream: ack.stream,
                sequence: ack.sequence,
            })
        })
    }
}

pub struct SystemJetStream;

impl IoClient for SystemJetStream {
    type Request = ConfigureRequest;
    type Response = ConfigureReport;
    type Error = JetStreamError;

    fn execute(&self, request: ConfigureRequest) -> Result<ConfigureReport, JetStreamError> {
        JetStreamSession::connect(&request.endpoint, request.credentials, "_INBOX")?
            .configure(request.topology)
    }
}
