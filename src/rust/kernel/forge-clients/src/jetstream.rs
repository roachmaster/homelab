//! Bounded, synchronous JetStream adapter for Forge IoClient consumers.

#[path = "jetstream_driver.rs"]
mod driver;

#[cfg(any(test, feature = "test-doubles"))]
pub use driver::memory;

use async_nats::jetstream::{
    consumer::{pull, AckPolicy, DeliverPolicy},
    stream::{self, DiscardPolicy, RetentionPolicy, StorageType},
    AckKind,
};
use driver::{AsyncNatsDriver, DeliveryOps, JetStreamDriver, StreamState};
use forge_core::io_client::IoClient;
use std::{fmt, sync::Arc, time::Duration};

pub const GUARDIAN_STREAM: &str = "FORGE_GUARDIANS";
pub const DEFECT_STREAM: &str = "FORGE_DEFECTS";
pub const TASK_STREAM: &str = "FORGE_TASKS";
pub const RELEASE_STREAM: &str = "FORGE_RELEASES";
pub const ORCHESTRATOR_STREAM: &str = "FORGE_ORCHESTRATOR";
pub const ADVISORY_STREAM: &str = "FORGE_TASK_ADVISORIES";
pub const ADVISORY_CONSUMER: &str = "forge-relay";
const MAX_DELIVERY_SUBJECT: &str = "$JS.EVENT.ADVISORY.CONSUMER.MAX_DELIVERIES.FORGE_TASKS.*";
const TASK_ROOT: &str = "forge.tasks.dispatch";
pub const WORKSPACE_STREAM: &str = "FORGE_WORKSPACES";
const WORKSPACE_SUBJECT: &str = "forge.workspaces.wake";
pub const WORKSPACE_PVC_READY_FILTER: &str = "forge.workspaces.pvc-ready.*";
pub const WORKSPACE_PR_READY_FILTER: &str = "forge.workspaces.pr-ready.*";
pub const GUARDIAN_PR_READY_CONSUMER: &str = "main-pr-ready";
const GUARDIAN_PR_READY_FILTER: &str = "forge.guardian.main.pr-ready.*";
const GUARDIAN_SUBJECTS: [&str; 3] = [
    "forge.guardian.main.*",
    "forge.guardian.rc.*",
    "forge.guardian.release.*",
];

pub fn workspace_pvc_ready_subject(agent: &str) -> String {
    format!("forge.workspaces.pvc-ready.{agent}")
}

pub fn workspace_pr_ready_subject(agent: &str) -> String {
    format!("forge.workspaces.pr-ready.{agent}")
}

pub fn workspace_pvc_ready_consumer(agent: &str) -> String {
    format!("pvc-ready-{agent}")
}

pub fn guardian_pr_ready_subject(agent: &str) -> String {
    format!("forge.guardian.main.pr-ready.{agent}")
}
const RELEASE_SUBJECT: &str = "forge.releases.ready";
const ORCHESTRATOR_SUBJECT: &str = "forge.orchestrator.restart.>";
pub const ORCHESTRATOR_CONSUMER: &str = "forge-release-orchestrator";
/// Default finite redelivery bound for `FORGE_ORCHESTRATOR / forge-release-orchestrator`.
pub const ORCHESTRATOR_MAX_DELIVER: i64 = 5;
const MAX_LIST_SUBJECT_MESSAGES: usize = 256;
const TIMEOUT: Duration = Duration::from_secs(5);

pub struct Credentials {
    pub username: String,
    pub password: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Topology {
    pub guardian_streams: bool,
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

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredMessage {
    pub sequence: u64,
    pub subject: String,
    pub payload: Vec<u8>,
    pub published_nanos: i128,
}

pub struct PullRequest {
    pub stream: &'static str,
    pub consumer: String,
    pub wait: Duration,
}

#[derive(Clone, Debug)]
pub(crate) struct DeliveryMetadata {
    pub delivered: i64,
    pub stream_sequence: u64,
    pub stream: String,
    pub consumer: String,
    pub published_nanos: i128,
}

/// A delivery remains unacknowledged unless its consumer explicitly executes the ack port.
pub struct Delivery {
    pub(crate) subject: String,
    pub(crate) payload: Vec<u8>,
    pub(crate) ack_wait: Duration,
    pub(crate) session_identity: Arc<()>,
    pub(crate) info: Result<DeliveryMetadata, JetStreamError>,
    pub(crate) ops: Arc<dyn DeliveryOps>,
}

impl Delivery {
    /// Actual consumer policy from the broker, including existing durable consumers.
    pub fn ack_wait(&self) -> Duration {
        self.ack_wait
    }

    pub fn delivery_count(&self) -> Result<i64, JetStreamError> {
        self.info
            .as_ref()
            .map(|info| info.delivered)
            .map_err(Clone::clone)
    }

    pub fn stream_sequence(&self) -> Result<u64, JetStreamError> {
        self.info
            .as_ref()
            .map(|info| info.stream_sequence)
            .map_err(Clone::clone)
    }

    pub fn payload(&self) -> &[u8] {
        &self.payload
    }

    pub fn subject(&self) -> &str {
        &self.subject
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
            TASK_STREAM
                | RELEASE_STREAM
                | WORKSPACE_STREAM
                | ADVISORY_STREAM
                | ORCHESTRATOR_STREAM
                | GUARDIAN_STREAM
                | DEFECT_STREAM
        ) || request.wait.is_zero()
            || request.wait > TIMEOUT
        {
            return Err(failed("invalid pull request"));
        }
        self.0.driver.pull_one(
            request.stream,
            &request.consumer,
            request.wait,
            &self.0.identity,
        )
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
    /// Permanently terminate a poison or exhausted delivery (`+TERM`) so the
    /// broker stops redelivering it.
    pub fn terminate(&self) -> Result<(), JetStreamError> {
        self.advise(AckKind::Term)
    }
    fn advise(&self, kind: AckKind) -> Result<(), JetStreamError> {
        self.session.ensure_delivery_owner(self.delivery)?;
        self.delivery.ops.ack_with(kind)
    }
}

impl IoClient for AcknowledgeClient<'_> {
    type Request = ();
    type Response = ();
    type Error = JetStreamError;

    fn execute(&self, (): ()) -> Result<(), JetStreamError> {
        self.session.ensure_delivery_owner(self.delivery)?;
        self.delivery.ops.double_ack()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JetStreamError(String);

impl JetStreamError {
    #[cfg(any(test, feature = "test-doubles"))]
    pub fn from_test(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}

impl fmt::Display for JetStreamError {
    fn fmt(&self, output: &mut fmt::Formatter<'_>) -> fmt::Result {
        output.write_str(&self.0)
    }
}

impl std::error::Error for JetStreamError {}

pub(crate) fn failed(operation: &str) -> JetStreamError {
    JetStreamError(format!("JetStream {operation} failed"))
}

pub const RELEASE_RECOVERY_SUBJECT: &str = "forge.kernel.release.recovery";
pub const ORCHESTRATOR_INBOX_PREFIX: &str = "_INBOX.orchestrator";

fn concrete_subject(subject: &str) -> Result<(), JetStreamError> {
    if subject.split('.').any(str::is_empty)
        || subject.bytes().any(|byte| {
            byte.is_ascii_whitespace() || byte.is_ascii_control() || matches!(byte, b'*' | b'>')
        })
    {
        return Err(failed("invalid concrete core subject"));
    }
    Ok(())
}

fn orchestrator_reply_subject(subject: &str) -> Result<(), JetStreamError> {
    concrete_subject(subject)?;
    if !subject
        .strip_prefix(ORCHESTRATOR_INBOX_PREFIX)
        .is_some_and(|suffix| suffix.starts_with('.'))
    {
        return Err(failed("reply outside orchestrator inbox"));
    }
    Ok(())
}

struct CoreConnection {
    runtime: tokio::runtime::Runtime,
    client: async_nats::Client,
}

/// One-shot capability for responding to a single inbound request.
///
/// The caller supplies only the payload. The inbox comes from the request.
/// ```compile_fail
/// use forge_clients::jetstream::ReplyHandle;
/// fn redirect(handle: ReplyHandle) {
///     handle.reply("_INBOX.orchestrator.another-request", Vec::new());
/// }
/// ```
pub struct ReplyHandle {
    connection: Arc<CoreConnection>,
    subject: async_nats::Subject,
}

impl ReplyHandle {
    pub fn reply(self, payload: Vec<u8>) -> Result<(), JetStreamError> {
        self.connection.runtime.block_on(async {
            tokio::time::timeout(TIMEOUT, async {
                self.connection
                    .client
                    .publish(self.subject, payload.into())
                    .await
                    .map_err(|_| failed("reply publish"))?;
                self.connection
                    .client
                    .flush()
                    .await
                    .map_err(|_| failed("reply flush"))
            })
            .await
            .map_err(|_| failed("reply timeout"))?
        })
    }
}

pub struct CoreRequest {
    pub payload: Vec<u8>,
    pub reply: ReplyHandle,
}

pub struct CoreSubscription {
    connection: Arc<CoreConnection>,
    subscriber: async_nats::Subscriber,
}

impl CoreSubscription {
    /// Receive one request. Messages without an admitted reply route are discarded.
    pub fn receive(&mut self, wait: Duration) -> Result<Option<CoreRequest>, JetStreamError> {
        use futures_util::StreamExt;

        let received = self.connection.runtime.block_on(async {
            tokio::time::timeout(wait, async {
                while let Some(message) = self.subscriber.next().await {
                    if let Some(subject) = message.reply {
                        if orchestrator_reply_subject(subject.as_str()).is_ok() {
                            return Ok(CoreRequest {
                                payload: message.payload.to_vec(),
                                reply: ReplyHandle {
                                    connection: Arc::clone(&self.connection),
                                    subject,
                                },
                            });
                        }
                    }
                }
                Err(failed("core subscription closed"))
            })
            .await
        });
        match received {
            Ok(result) => result.map(Some),
            Err(_) => Ok(None),
        }
    }
}

pub struct JetStreamSession {
    identity: Arc<()>,
    driver: Arc<dyn JetStreamDriver>,
    core: Option<Arc<CoreConnection>>,
}

impl JetStreamSession {
    pub fn connect(
        endpoint: &str,
        credentials: Credentials,
        inbox_prefix: &str,
    ) -> Result<Self, JetStreamError> {
        let driver = AsyncNatsDriver::connect(endpoint, credentials, inbox_prefix)?;
        Ok(Self {
            identity: Arc::new(()),
            driver: Arc::new(driver),
            core: None,
        })
    }

    /// Opt in to core request/reply using the same credentials as the JetStream session.
    pub fn connect_with_core(
        endpoint: &str,
        credentials: Credentials,
        inbox_prefix: &str,
    ) -> Result<Self, JetStreamError> {
        if credentials.username.trim().is_empty() || credentials.password.trim().is_empty() {
            return Err(failed("missing core credentials"));
        }
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .map_err(|_| failed("core runtime startup"))?;
        let client = runtime
            .block_on(async {
                tokio::time::timeout(
                    TIMEOUT,
                    async_nats::ConnectOptions::new()
                        .user_and_password(
                            credentials.username.clone(),
                            credentials.password.clone(),
                        )
                        .custom_inbox_prefix(inbox_prefix)
                        .connection_timeout(TIMEOUT)
                        .connect(endpoint),
                )
                .await
            })
            .map_err(|_| failed("core connection timeout"))?
            .map_err(|_| failed("core authentication or connection"))?;
        let mut session = Self::connect(endpoint, credentials, inbox_prefix)?;
        session.core = Some(Arc::new(CoreConnection { runtime, client }));
        Ok(session)
    }

    /// Issue an exact-subject core NATS request within the supplied deadline.
    pub fn request(
        &self,
        subject: &str,
        payload: Vec<u8>,
        timeout: Duration,
    ) -> Result<Vec<u8>, JetStreamError> {
        concrete_subject(subject)?;
        if timeout.is_zero() {
            return Err(failed("invalid core request timeout"));
        }
        let core = self
            .core
            .as_ref()
            .ok_or_else(|| failed("core transport unavailable"))?;
        core.runtime.block_on(async {
            let request = async_nats::Request::new()
                .inbox(core.client.new_inbox())
                .payload(payload.into())
                .timeout(Some(timeout));
            tokio::time::timeout(
                timeout,
                core.client.send_request(subject.to_owned(), request),
            )
            .await
            .map_err(|_| failed("core request timeout"))?
            .map(|message| message.payload.to_vec())
            .map_err(|_| failed("core request"))
        })
    }

    /// Subscribe to one exact subject. Only requests with concrete orchestrator
    /// reply inboxes can yield a reply capability.
    pub fn subscribe_core(&self, subject: &str) -> Result<CoreSubscription, JetStreamError> {
        concrete_subject(subject)?;
        let core = self
            .core
            .as_ref()
            .ok_or_else(|| failed("core transport unavailable"))?;
        let subscriber = core.runtime.block_on(async {
            tokio::time::timeout(TIMEOUT, async {
                let subscriber = core
                    .client
                    .subscribe(subject.to_owned())
                    .await
                    .map_err(|_| failed("core subscribe"))?;
                core.client
                    .flush()
                    .await
                    .map_err(|_| failed("core subscribe flush"))?;
                Ok(subscriber)
            })
            .await
            .map_err(|_| failed("core subscribe timeout"))?
        })?;
        Ok(CoreSubscription {
            connection: Arc::clone(core),
            subscriber,
        })
    }

    /// Construct a `JetStreamSession` backed by an injected offline `ScriptedJetStreamDriver`.
    #[cfg(any(test, feature = "test-doubles"))]
    pub fn from_scripted(driver: memory::ScriptedJetStreamDriver) -> Self {
        Self {
            identity: Arc::new(()),
            driver: Arc::new(driver),
            core: None,
        }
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
            .info
            .as_ref()
            .map_err(|_| failed("advisory metadata"))?;
        if metadata.stream != ADVISORY_STREAM
            || metadata.consumer != ADVISORY_CONSUMER
            || sequence == 0
        {
            return Err(failed("unexpected advisory route"));
        }
        match self.driver.original_raw_message(TASK_STREAM, sequence)? {
            Some(m)
                if m.sequence == sequence
                    && m.time_nanos <= metadata.published_nanos
                    && m.subject == format!("{TASK_ROOT}.{pool}") =>
            {
                Ok(m.msg_id)
            }
            Some(_) | None => Ok(None),
        }
    }

    pub fn check_connection(&self) -> Result<(), JetStreamError> {
        self.driver.check_connection()
    }

    pub fn check_streams(&self) -> Result<(), JetStreamError> {
        for name in [TASK_STREAM, RELEASE_STREAM] {
            self.driver.check_stream(name)?;
        }
        Ok(())
    }

    /// Ensure an existing durable consumer has a finite `max_deliver` ceiling,
    /// upgrading `-1` (unlimited) in place when permitted, and return the
    /// effective delivery ceiling (`min(broker_max_deliver, max_deliver)`).
    pub fn ensure_consumer_max_deliver(
        &self,
        stream: &str,
        consumer: &str,
        max_deliver: i64,
    ) -> Result<i64, JetStreamError> {
        if !(2..=100).contains(&max_deliver) {
            return Err(failed("invalid consumer max_deliver bound"));
        }
        let info = self.driver.consumer_info(stream, consumer)?;
        if info.config.max_deliver > 0 {
            return Ok(info.config.max_deliver.min(max_deliver));
        }
        let mut config = info.config;
        config.max_deliver = max_deliver;
        let updated = self.driver.update_consumer(stream, config)?;
        if updated.config.max_deliver != max_deliver {
            return Err(failed("unconfirmed consumer delivery limit"));
        }
        Ok(max_deliver)
    }

    /// Read up to `limit` (clamped to 256) stored messages matching `subject`
    /// from `stream` in sequence order without creating a consumer or mutating
    /// stream state.
    pub fn list_subject_messages(
        &self,
        stream: &str,
        subject: &str,
        limit: usize,
    ) -> Result<Vec<StoredMessage>, JetStreamError> {
        if stream.is_empty() || subject.is_empty() || limit == 0 {
            return Err(failed("invalid stream message listing request"));
        }
        self.driver
            .list_subject_messages(stream, subject, limit.min(MAX_LIST_SUBJECT_MESSAGES))
    }

    /// Apply and verify declarative stream/consumer topology against this session's driver.
    pub fn configure_topology(
        &self,
        topology: Topology,
    ) -> Result<ConfigureReport, JetStreamError> {
        self.configure(topology)
    }

    fn configure(&self, topology: Topology) -> Result<ConfigureReport, JetStreamError> {
        if topology
            .task_max_deliver
            .is_some_and(|limit| !(2..=100).contains(&limit))
            || topology.task_max_deliver.is_some() && topology.task_max_age.is_zero()
        {
            return Err(failed("finite redelivery requires bounded task retention"));
        }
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
        ensure_stream(
            self.driver.as_ref(),
            stream::Config {
                name: ADVISORY_STREAM.into(),
                subjects: vec![MAX_DELIVERY_SUBJECT.into()],
                retention: RetentionPolicy::WorkQueue,
                discard: DiscardPolicy::New,
                max_bytes: topology.release_max_bytes,
                ..stream_defaults()
            },
        )?;
        ensure_consumer(
            self.driver.as_ref(),
            ADVISORY_STREAM,
            ADVISORY_CONSUMER,
            MAX_DELIVERY_SUBJECT,
            None,
        )?;
        let _ = ensure_stream(self.driver.as_ref(), task_config)?;
        let workspaces = stream::Config {
            name: WORKSPACE_STREAM.into(),
            subjects: vec![
                WORKSPACE_SUBJECT.into(),
                WORKSPACE_PVC_READY_FILTER.into(),
                WORKSPACE_PR_READY_FILTER.into(),
            ],
            ..release_config.clone()
        };
        if !topology.workspace_consumers.is_empty() {
            let _ = ensure_stream(self.driver.as_ref(), workspaces)?;
            for proxy in &topology.workspace_consumers {
                ensure_consumer(
                    self.driver.as_ref(),
                    WORKSPACE_STREAM,
                    proxy,
                    WORKSPACE_SUBJECT,
                    None,
                )?;
                ensure_consumer(
                    self.driver.as_ref(),
                    WORKSPACE_STREAM,
                    &workspace_pvc_ready_consumer(proxy),
                    &workspace_pvc_ready_subject(proxy),
                    None,
                )?;
            }
        }
        if topology.guardian_streams {
            let sources = if topology.workspace_consumers.is_empty() {
                None
            } else {
                let subject_transforms = topology
                    .workspace_consumers
                    .iter()
                    .map(|agent| stream::SubjectTransform {
                        source: workspace_pr_ready_subject(agent),
                        destination: guardian_pr_ready_subject(agent),
                    })
                    .collect();
                Some(vec![stream::Source {
                    name: WORKSPACE_STREAM.into(),
                    subject_transforms,
                    ..Default::default()
                }])
            };
            ensure_stream(
                self.driver.as_ref(),
                stream::Config {
                    name: GUARDIAN_STREAM.into(),
                    subjects: GUARDIAN_SUBJECTS.map(str::to_owned).to_vec(),
                    sources,
                    ..release_config.clone()
                },
            )?;
            ensure_stream(
                self.driver.as_ref(),
                stream::Config {
                    name: DEFECT_STREAM.into(),
                    subjects: ["forge.defects.main.*", "forge.defects.rc.*", "forge.defects.release.*"]
                        .map(str::to_owned)
                        .to_vec(),
                    ..release_config.clone()
                },
            )?;
            for (tier, filter) in [
                ("main", "forge.guardian.main.*"),
                ("rc", "forge.guardian.rc.evaluate"),
                ("release", "forge.guardian.release.evaluate"),
            ] {
                ensure_consumer(self.driver.as_ref(), GUARDIAN_STREAM, tier, filter, None)?;
            }
            if !topology.workspace_consumers.is_empty() {
                ensure_consumer(
                    self.driver.as_ref(),
                    GUARDIAN_STREAM,
                    GUARDIAN_PR_READY_CONSUMER,
                    GUARDIAN_PR_READY_FILTER,
                    None,
                )?;
            }
        }
        let _ = ensure_stream(self.driver.as_ref(), release_config.clone())?;
        let _ = ensure_stream(
            self.driver.as_ref(),
            stream::Config {
                name: ORCHESTRATOR_STREAM.into(),
                subjects: vec![ORCHESTRATOR_SUBJECT.into()],
                ..release_config
            },
        )?;
        ensure_consumer(
            self.driver.as_ref(),
            ORCHESTRATOR_STREAM,
            ORCHESTRATOR_CONSUMER,
            ORCHESTRATOR_SUBJECT,
            Some(ORCHESTRATOR_MAX_DELIVER),
        )?;
        for pool in &topology.task_pools {
            ensure_consumer(
                self.driver.as_ref(),
                TASK_STREAM,
                pool,
                &format!("{TASK_ROOT}.{pool}"),
                topology.task_max_deliver,
            )?;
        }
        for service in &topology.release_consumers {
            ensure_consumer(
                self.driver.as_ref(),
                RELEASE_STREAM,
                service,
                RELEASE_SUBJECT,
                None,
            )?;
        }
        retire_empty_consumers(
            self.driver.as_ref(),
            TASK_STREAM,
            &topology.retire_empty_task_consumers,
        )?;
        Ok(ConfigureReport {
            task_consumers: topology.task_pools.len(),
            release_consumers: topology.release_consumers.len(),
            workspace_consumers: topology.workspace_consumers.len(),
        })
    }
}

fn retire_empty_consumers(
    driver: &dyn JetStreamDriver,
    stream_name: &str,
    targets: &[String],
) -> Result<(), JetStreamError> {
    if targets.is_empty() {
        return Ok(());
    }
    for name in driver.consumer_names(stream_name)? {
        if !targets.contains(&name) {
            continue;
        }
        let info = driver.consumer_info(stream_name, &name)?;
        if info.num_pending != 0 || info.num_ack_pending != 0 || info.num_waiting != 0 {
            return Err(JetStreamError(format!(
                "JetStream consumer {name} is not empty"
            )));
        }
        driver.delete_consumer(stream_name, &name)?;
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

fn ensure_stream(
    driver: &dyn JetStreamDriver,
    desired: stream::Config,
) -> Result<StreamState, JetStreamError> {
    let stream = driver.get_or_create_stream(desired.clone())?;
    let actual = &stream.config;
    let add_workspace_subjects = desired.name == WORKSPACE_STREAM
        && actual.subjects.as_slice() == [WORKSPACE_SUBJECT];
    let add_guardian_source = desired.name == GUARDIAN_STREAM
        && actual.subjects.as_slice() == GUARDIAN_SUBJECTS
        && actual.sources.as_ref().is_none_or(Vec::is_empty)
        && desired.sources.is_some();
    let sources_match = actual.sources.as_deref().unwrap_or_default()
        == desired.sources.as_deref().unwrap_or_default();
    if (!add_workspace_subjects && actual.subjects != desired.subjects)
        || (!add_guardian_source && !sources_match)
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
        let created = stream.created_nanos;
        let mut config = actual.clone();
        config.max_age = desired.max_age;
        let installed = driver.update_stream(config)?;
        let refreshed = driver.get_stream_info(TASK_STREAM)?;
        if installed.created_nanos != created
            || refreshed.created_nanos != created
            || refreshed.config.max_age != desired.max_age
        {
            return Err(failed("task retention update did not preserve the stream"));
        }
        return Ok(refreshed);
    }
    if add_workspace_subjects || add_guardian_source {
        // Expand the existing streams in place so the retained messages and
        // durable consumer positions survive the topology cutover.
        let mut config = actual.clone();
        config.subjects.clone_from(&desired.subjects);
        config.sources.clone_from(&desired.sources);
        let updated = driver.update_stream(config)?;
        let refreshed = driver.get_stream_info(&desired.name)?;
        if updated.created_nanos != stream.created_nanos
            || refreshed.created_nanos != stream.created_nanos
            || refreshed.config.subjects != desired.subjects
            || refreshed.config.sources != desired.sources
        {
            return Err(failed("workspace publish topology update did not preserve the stream"));
        }
        return Ok(refreshed);
    }
    Ok(stream)
}

fn matches_filter_subject(actual: &async_nats::jetstream::consumer::Config, subject: &str) -> bool {
    actual.filter_subject == subject
        || (actual.filter_subject.is_empty() && actual.filter_subjects.as_slice() == [subject])
}

fn is_unlimited_deliver(limit: i64) -> bool {
    limit <= 0
}

fn ensure_consumer(
    driver: &dyn JetStreamDriver,
    stream_name: &str,
    name: &str,
    subject: &str,
    max_deliver: Option<i64>,
) -> Result<(), JetStreamError> {
    let consumer = driver.get_or_create_consumer(
        stream_name,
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
    )?;
    let actual = &consumer.config;
    if !matches_filter_subject(actual, subject)
        || actual.ack_policy != AckPolicy::Explicit
        || actual.deliver_policy != DeliverPolicy::All
        || actual.max_ack_pending != 32
    {
        return Err(JetStreamError(format!(
            "JetStream consumer {name} differs from its declaration"
        )));
    }
    if let Some(desired) = max_deliver {
        if actual.max_deliver != desired {
            if !is_unlimited_deliver(actual.max_deliver) {
                return Err(failed("consumer delivery limit drift"));
            }
            // Keep the durable, its offsets, ack_wait and every unrelated server setting.
            let mut config = actual.clone();
            config.max_deliver = desired;
            let updated = driver.update_consumer(stream_name, config)?;
            let confirmed = if updated.config.max_deliver == desired {
                true
            } else {
                driver.consumer_info(stream_name, name)?.config.max_deliver == desired
            };
            if !confirmed {
                return Err(failed("unconfirmed task delivery limit"));
            }
        }
    }
    Ok(())
}

impl IoClient for JetStreamSession {
    type Request = PublishRequest;
    type Response = PublishReceipt;
    type Error = JetStreamError;

    fn execute(&self, request: PublishRequest) -> Result<PublishReceipt, JetStreamError> {
        self.driver.publish(request)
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

#[cfg(test)]
#[path = "jetstream_tests.rs"]
mod tests;

#[cfg(test)]
mod core_subject_tests {
    use super::*;

    #[test]
    fn both_core_entrypoints_reject_wildcards_before_transport_access() {
        let session = JetStreamSession::from_scripted(memory::ScriptedJetStreamDriver::new());
        for subject in ["*", ">", "forge.*.recovery", "forge.kernel.>"] {
            let request = session.request(subject, Vec::new(), TIMEOUT).unwrap_err();
            let subscribe = session.subscribe_core(subject).err().unwrap();
            assert_eq!(
                request.to_string(),
                "JetStream invalid concrete core subject failed"
            );
            assert_eq!(subscribe.to_string(), request.to_string());
        }
    }

    #[test]
    fn core_connect_requires_both_credentials_before_transport_access() {
        for (username, password) in [("", "password"), ("responder", ""), ("responder", "  ")] {
            let error = JetStreamSession::connect_with_core(
                "invalid endpoint",
                Credentials {
                    username: username.into(),
                    password: password.into(),
                },
                ORCHESTRATOR_INBOX_PREFIX,
            )
            .err()
            .expect("empty credentials must fail before the endpoint is used");
            assert_eq!(error.to_string(), "JetStream missing core credentials failed");
        }
    }

    #[test]
    #[ignore = "requires a disposable NATS server with the deployment release recovery ACLs"]
    fn core_round_trip_against_scoped_broker() {
        fn connect(
            endpoint: &str,
            username: &str,
            password: &str,
            inbox_prefix: &str,
        ) -> Result<JetStreamSession, JetStreamError> {
            JetStreamSession::connect_with_core(
                endpoint,
                Credentials {
                    username: username.into(),
                    password: password.into(),
                },
                inbox_prefix,
            )
        }

        let endpoint = std::env::var("FORGE_CORE_ACL_FIXTURE_URL").unwrap();
        let connect_orchestrator_inbox =
            |username, password| connect(&endpoint, username, password, ORCHESTRATOR_INBOX_PREFIX);
        assert!(connect_orchestrator_inbox("release-recovery-responder", "wrong").is_err());
        assert!(connect_orchestrator_inbox("release-recovery-responder", "").is_err());
        let responder =
            connect_orchestrator_inbox("release-recovery-responder", "test-responder").unwrap();
        let requester = connect_orchestrator_inbox("orchestrator", "test-orchestrator").unwrap();
        let denied = connect(&endpoint, "guardian", "test-guardian", "_INBOX.FORGE.GUARDIAN")
            .unwrap();
        let mut subscription = responder.subscribe_core(RELEASE_RECOVERY_SUBJECT).unwrap();
        let wait = Duration::from_millis(200);
        let started = std::time::Instant::now();
        assert!(requester
            .request(RELEASE_RECOVERY_SUBJECT, Vec::new(), wait)
            .is_err());
        assert!(started.elapsed() >= wait);
        assert!(started.elapsed() < Duration::from_secs(2));
        let abandoned = subscription.receive(TIMEOUT).unwrap().unwrap();
        assert!(abandoned.payload.is_empty());
        assert!(denied
            .request(RELEASE_RECOVERY_SUBJECT, b"denied".to_vec(), wait)
            .is_err());
        assert!(subscription.receive(wait).unwrap().is_none());

        let worker = std::thread::spawn(move || {
            let request = subscription.receive(TIMEOUT).unwrap().unwrap();
            assert_eq!(request.payload, b"enumerate");
            request.reply.reply(b"response".to_vec()).unwrap();
        });
        assert_eq!(
            requester
                .request(RELEASE_RECOVERY_SUBJECT, b"enumerate".to_vec(), TIMEOUT)
                .unwrap(),
            b"response",
        );
        worker.join().unwrap();
    }

    #[test]
    fn replies_require_a_concrete_child_of_the_orchestrator_inbox() {
        assert!(orchestrator_reply_subject("_INBOX.orchestrator.token").is_ok());
        for subject in [
            "_INBOX.orchestrator",
            "_INBOX.orchestrator.>",
            "_INBOX.orchestrator.*",
            "_INBOX.orchestrator.",
            "_INBOX.orchestrator-elsewhere.token",
            "forge.kernel.release.recovery",
        ] {
            assert!(orchestrator_reply_subject(subject).is_err(), "{subject}");
        }
    }
}
