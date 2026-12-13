//! Internal synchronous driver boundary and in-memory double for `forge-clients::jetstream`.

use super::{
    failed, Credentials, Delivery, DeliveryMetadata, JetStreamError, PublishReceipt,
    PublishRequest, StoredMessage, ADVISORY_STREAM, TASK_STREAM, TIMEOUT,
};
use async_nats::jetstream::{
    consumer::{self, pull, FromConsumer},
    message::PublishMessage,
    stream, AckKind, Context, Message,
};
use futures_util::StreamExt;
use std::sync::Arc;
use std::time::Duration;
use tokio::runtime::{Builder, Runtime};

#[derive(Clone, Debug)]
pub(crate) struct StreamState {
    pub config: stream::Config,
    pub created_nanos: i128,
}

#[derive(Clone, Debug)]
pub(crate) struct ConsumerState {
    pub config: consumer::Config,
    pub num_pending: u64,
    pub num_ack_pending: usize,
    pub num_waiting: usize,
}

#[derive(Clone, Debug)]
pub(crate) struct RawStreamMsg {
    pub sequence: u64,
    pub time_nanos: i128,
    pub subject: String,
    pub msg_id: Option<String>,
}

pub(crate) trait DeliveryOps: Send + Sync {
    fn ack_with(&self, kind: AckKind) -> Result<(), JetStreamError>;
    fn double_ack(&self) -> Result<(), JetStreamError>;
}

pub(crate) trait JetStreamDriver: Send + Sync {
    fn pull_one(
        &self,
        stream: &str,
        consumer: &str,
        wait: Duration,
        session_identity: &Arc<()>,
    ) -> Result<Option<Delivery>, JetStreamError>;
    fn original_raw_message(
        &self,
        stream: &str,
        sequence: u64,
    ) -> Result<Option<RawStreamMsg>, JetStreamError>;
    fn check_connection(&self) -> Result<(), JetStreamError>;
    fn check_stream(&self, name: &str) -> Result<(), JetStreamError>;
    fn get_or_create_stream(&self, desired: stream::Config) -> Result<StreamState, JetStreamError>;
    fn update_stream(&self, config: stream::Config) -> Result<StreamState, JetStreamError>;
    fn get_stream_info(&self, name: &str) -> Result<StreamState, JetStreamError>;
    fn consumer_names(&self, stream: &str) -> Result<Vec<String>, JetStreamError>;
    fn consumer_info(&self, stream: &str, name: &str) -> Result<ConsumerState, JetStreamError>;
    fn get_or_create_consumer(
        &self,
        stream: &str,
        name: &str,
        cfg: pull::Config,
    ) -> Result<ConsumerState, JetStreamError>;
    fn update_consumer(
        &self,
        stream: &str,
        cfg: consumer::Config,
    ) -> Result<ConsumerState, JetStreamError>;
    fn delete_consumer(&self, stream: &str, name: &str) -> Result<(), JetStreamError>;
    fn publish(&self, request: PublishRequest) -> Result<PublishReceipt, JetStreamError>;
    fn list_subject_messages(
        &self,
        stream: &str,
        subject: &str,
        limit: usize,
    ) -> Result<Vec<StoredMessage>, JetStreamError>;
}

struct NativeDeliveryOps {
    runtime: Arc<Runtime>,
    message: Message,
}

impl DeliveryOps for NativeDeliveryOps {
    fn ack_with(&self, kind: AckKind) -> Result<(), JetStreamError> {
        self.runtime.block_on(async {
            tokio::time::timeout(TIMEOUT, self.message.ack_with(kind))
                .await
                .map_err(|_| failed("delivery advisory timeout"))?
                .map_err(|_| failed("delivery advisory"))
        })
    }

    fn double_ack(&self) -> Result<(), JetStreamError> {
        self.runtime.block_on(async {
            tokio::time::timeout(TIMEOUT, self.message.double_ack())
                .await
                .map_err(|_| failed("acknowledgment timeout"))?
                .map_err(|_| failed("delivery acknowledgment"))
        })
    }
}

pub(crate) struct AsyncNatsDriver {
    runtime: Arc<Runtime>,
    context: Context,
}

impl AsyncNatsDriver {
    pub(crate) fn connect(
        endpoint: &str,
        credentials: Credentials,
        inbox_prefix: &str,
    ) -> Result<Self, JetStreamError> {
        let runtime = Arc::new(
            Builder::new_multi_thread()
                .worker_threads(1)
                .enable_all()
                .build()
                .map_err(|_| failed("runtime startup"))?,
        );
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
        Ok(Self { runtime, context })
    }
}

fn stream_state(info: &stream::Info) -> StreamState {
    StreamState {
        config: info.config.clone(),
        created_nanos: info.created.unix_timestamp_nanos(),
    }
}

fn consumer_state(info: &consumer::Info) -> ConsumerState {
    ConsumerState {
        config: info.config.clone(),
        num_pending: info.num_pending,
        num_ack_pending: info.num_ack_pending,
        num_waiting: info.num_waiting,
    }
}

impl JetStreamDriver for AsyncNatsDriver {
    fn pull_one(
        &self,
        stream_name: &str,
        consumer_name: &str,
        wait: Duration,
        session_identity: &Arc<()>,
    ) -> Result<Option<Delivery>, JetStreamError> {
        self.runtime.block_on(async {
            let stream = self
                .context
                .get_stream(stream_name)
                .await
                .map_err(|_| failed("stream lookup"))?;
            let consumer = stream
                .get_consumer::<pull::Config>(consumer_name)
                .await
                .map_err(|_| failed("consumer lookup"))?;
            let ack_wait = consumer.cached_info().config.ack_wait;
            let mut batch = consumer
                .batch()
                .max_messages(1)
                .expires(wait)
                .messages()
                .await
                .map_err(|_| failed("pull"))?;
            match tokio::time::timeout(wait + Duration::from_secs(1), batch.next()).await {
                Ok(Some(Ok(message))) => {
                    let subject = message.subject.to_string();
                    let payload = message.payload.to_vec();
                    let info = message
                        .info()
                        .map(|m| DeliveryMetadata {
                            delivered: m.delivered,
                            stream_sequence: m.stream_sequence,
                            stream: m.stream.to_string(),
                            consumer: m.consumer.to_string(),
                            published_nanos: m.published.unix_timestamp_nanos(),
                        })
                        .map_err(|_| failed("delivery metadata"));
                    let ops: Arc<dyn DeliveryOps> = Arc::new(NativeDeliveryOps {
                        runtime: Arc::clone(&self.runtime),
                        message,
                    });
                    Ok(Some(Delivery {
                        subject,
                        payload,
                        ack_wait,
                        session_identity: Arc::clone(session_identity),
                        info,
                        ops,
                    }))
                }
                Ok(None) => Ok(None),
                _ => Err(failed("delivery")),
            }
        })
    }

    fn original_raw_message(
        &self,
        stream_name: &str,
        sequence: u64,
    ) -> Result<Option<RawStreamMsg>, JetStreamError> {
        let lookup_err = if stream_name == TASK_STREAM {
            "task stream lookup"
        } else {
            "stream lookup"
        };
        let _ = ADVISORY_STREAM;
        self.runtime.block_on(async {
            let stream = self
                .context
                .get_stream_no_info(stream_name)
                .await
                .map_err(|_| failed(lookup_err))?;
            match stream.get_raw_message(sequence).await {
                Ok(m) => Ok(Some(RawStreamMsg {
                    sequence: m.sequence,
                    time_nanos: m.time.unix_timestamp_nanos(),
                    subject: m.subject.to_string(),
                    msg_id: m.headers.get("Nats-Msg-Id").map(ToString::to_string),
                })),
                Err(e) if matches!(e.kind(), stream::RawMessageErrorKind::NoMessageFound) => {
                    Ok(None)
                }
                Err(_) => Err(failed("original task lookup")),
            }
        })
    }

    fn check_connection(&self) -> Result<(), JetStreamError> {
        self.runtime
            .block_on(async { tokio::time::timeout(TIMEOUT, self.context.client().flush()).await })
            .map_err(|_| failed("connection check timeout"))?
            .map_err(|_| failed("connection check"))
    }

    fn check_stream(&self, name: &str) -> Result<(), JetStreamError> {
        self.runtime.block_on(async {
            self.context
                .get_stream(name)
                .await
                .map_err(|_| failed(&format!("stream readiness for {name}")))?;
            Ok(())
        })
    }

    fn get_or_create_stream(&self, desired: stream::Config) -> Result<StreamState, JetStreamError> {
        let name = desired.name.clone();
        self.runtime.block_on(async {
            let stream = self
                .context
                .get_or_create_stream(desired)
                .await
                .map_err(|_| failed(&format!("stream {name}")))?;
            Ok(stream_state(stream.cached_info()))
        })
    }

    fn update_stream(&self, config: stream::Config) -> Result<StreamState, JetStreamError> {
        self.runtime.block_on(async {
            let info = self
                .context
                .update_stream(config)
                .await
                .map_err(|_| failed("updating task notification retention"))?;
            Ok(stream_state(&info))
        })
    }

    fn get_stream_info(&self, name: &str) -> Result<StreamState, JetStreamError> {
        self.runtime.block_on(async {
            let stream = self
                .context
                .get_stream(name)
                .await
                .map_err(|_| failed("reading installed task retention"))?;
            Ok(stream_state(stream.cached_info()))
        })
    }

    fn consumer_names(&self, stream_name: &str) -> Result<Vec<String>, JetStreamError> {
        self.runtime.block_on(async {
            let stream = self
                .context
                .get_stream(stream_name)
                .await
                .map_err(|_| failed("consumer inventory"))?;
            let mut names = stream.consumer_names();
            let mut out = Vec::new();
            while let Some(name) = names.next().await {
                out.push(name.map_err(|_| failed("consumer inventory"))?);
            }
            Ok(out)
        })
    }

    fn consumer_info(
        &self,
        stream_name: &str,
        consumer_name: &str,
    ) -> Result<ConsumerState, JetStreamError> {
        self.runtime.block_on(async {
            let stream = self
                .context
                .get_stream(stream_name)
                .await
                .map_err(|_| failed(&format!("retiring consumer {consumer_name}")))?;
            let consumer = stream
                .get_consumer::<pull::Config>(consumer_name)
                .await
                .map_err(|_| failed(&format!("retiring consumer {consumer_name}")))?;
            Ok(consumer_state(consumer.cached_info()))
        })
    }

    fn get_or_create_consumer(
        &self,
        stream_name: &str,
        consumer_name: &str,
        cfg: pull::Config,
    ) -> Result<ConsumerState, JetStreamError> {
        self.runtime.block_on(async {
            let stream = self
                .context
                .get_stream(stream_name)
                .await
                .map_err(|_| failed(&format!("consumer {consumer_name}")))?;
            let consumer = stream
                .get_or_create_consumer(consumer_name, cfg)
                .await
                .map_err(|_| failed(&format!("consumer {consumer_name}")))?;
            Ok(consumer_state(consumer.cached_info()))
        })
    }

    fn update_consumer(
        &self,
        stream_name: &str,
        cfg: consumer::Config,
    ) -> Result<ConsumerState, JetStreamError> {
        self.runtime.block_on(async {
            let stream = self
                .context
                .get_stream(stream_name)
                .await
                .map_err(|_| failed("update task delivery limit"))?;
            let pull_cfg = pull::Config::try_from_consumer_config(cfg)
                .map_err(|_| failed("existing pull configuration"))?;
            let updated = stream
                .update_consumer(pull_cfg)
                .await
                .map_err(|_| failed("update task delivery limit"))?;
            Ok(consumer_state(updated.cached_info()))
        })
    }

    fn delete_consumer(&self, stream_name: &str, name: &str) -> Result<(), JetStreamError> {
        self.runtime.block_on(async {
            let stream = self
                .context
                .get_stream(stream_name)
                .await
                .map_err(|_| failed(&format!("retiring consumer {name}")))?;
            stream
                .delete_consumer(name)
                .await
                .map_err(|_| failed(&format!("retiring consumer {name}")))?;
            Ok(())
        })
    }

    fn publish(&self, request: PublishRequest) -> Result<PublishReceipt, JetStreamError> {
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

    fn list_subject_messages(
        &self,
        stream_name: &str,
        subject: &str,
        limit: usize,
    ) -> Result<Vec<StoredMessage>, JetStreamError> {
        self.runtime.block_on(async {
            let stream = self
                .context
                .get_stream_no_info(stream_name)
                .await
                .map_err(|_| failed("stream lookup"))?;
            let mut records = Vec::new();
            let mut next_seq: u64 = 1;
            while records.len() < limit {
                match stream
                    .get_first_raw_message_by_subject(subject, next_seq)
                    .await
                {
                    Ok(msg) => {
                        next_seq = msg.sequence.saturating_add(1);
                        records.push(StoredMessage {
                            sequence: msg.sequence,
                            subject: msg.subject.to_string(),
                            payload: msg.payload.to_vec(),
                            published_nanos: msg.time.unix_timestamp_nanos(),
                        });
                    }
                    Err(e) if matches!(e.kind(), stream::RawMessageErrorKind::NoMessageFound) => {
                        break;
                    }
                    Err(_) => return Err(failed("stream message listing")),
                }
            }
            Ok(records)
        })
    }
}

#[cfg(any(test, feature = "test-doubles"))]
pub mod memory {
    use super::*;
    use async_nats::jetstream::consumer::{AckPolicy, DeliverPolicy};
    use std::collections::{BTreeMap, VecDeque};
    use std::sync::Mutex;

    #[derive(Clone, Debug)]
    pub struct ScriptedDeliverySpec {
        pub subject: String,
        pub payload: Vec<u8>,
        pub ack_wait: Duration,
        pub delivered: i64,
        pub stream_sequence: u64,
        pub stream: String,
        pub consumer: String,
        pub published_nanos: i128,
        pub metadata_error: bool,
        pub ack_error: Option<JetStreamError>,
        pub double_ack_error: Option<JetStreamError>,
    }

    impl ScriptedDeliverySpec {
        pub fn simple(
            stream: impl Into<String>,
            consumer: impl Into<String>,
            subject: impl Into<String>,
            payload: impl Into<Vec<u8>>,
        ) -> Self {
            Self {
                subject: subject.into(),
                payload: payload.into(),
                ack_wait: Duration::from_secs(30),
                delivered: 1,
                stream_sequence: 1,
                stream: stream.into(),
                consumer: consumer.into(),
                published_nanos: 1_000_000_000,
                metadata_error: false,
                ack_error: None,
                double_ack_error: None,
            }
        }
    }

    #[derive(Clone, Debug, PartialEq, Eq)]
    pub enum AckAction {
        Progress,
        Nak(Option<Duration>),
        Term,
        DoubleAck,
    }

    struct ScriptedDeliveryOps {
        actions: Arc<Mutex<Vec<AckAction>>>,
        ack_error: Option<JetStreamError>,
        double_ack_error: Option<JetStreamError>,
    }

    impl DeliveryOps for ScriptedDeliveryOps {
        fn ack_with(&self, kind: AckKind) -> Result<(), JetStreamError> {
            let action = match kind {
                AckKind::Progress => AckAction::Progress,
                AckKind::Nak(delay) => AckAction::Nak(delay),
                AckKind::Term => AckAction::Term,
                _ => AckAction::Progress,
            };
            self.actions
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .push(action);
            if let Some(err) = &self.ack_error {
                return Err(err.clone());
            }
            Ok(())
        }

        fn double_ack(&self) -> Result<(), JetStreamError> {
            self.actions
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .push(AckAction::DoubleAck);
            if let Some(err) = &self.double_ack_error {
                return Err(err.clone());
            }
            Ok(())
        }
    }

    #[derive(Default)]
    struct DriverState {
        streams: BTreeMap<String, StreamState>,
        consumers: BTreeMap<(String, String), ConsumerState>,
        raw_messages: BTreeMap<(String, u64), RawStreamMsg>,
        pull_queue: VecDeque<Result<Option<ScriptedDeliverySpec>, JetStreamError>>,
        pull_calls: Vec<(String, String, Duration)>,
        published: Vec<(u64, PublishRequest)>,
        ack_actions: Arc<Mutex<Vec<AckAction>>>,
        connection_error: Option<JetStreamError>,
        stream_lookup_error: BTreeMap<String, JetStreamError>,
        consumer_lookup_error: BTreeMap<(String, String), JetStreamError>,
        update_consumer_error: Option<JetStreamError>,
        update_consumer_stale_response: bool,
        update_consumer_ignore_max_deliver: bool,
        raw_lookup_error: Option<JetStreamError>,
        publish_error: Option<JetStreamError>,
        update_stream_preserve_created: bool,
        next_sequence: u64,
    }

    #[derive(Clone, Default)]
    pub struct ScriptedJetStreamDriver {
        state: Arc<Mutex<DriverState>>,
    }

    impl ScriptedJetStreamDriver {
        pub fn new() -> Self {
            let s = Self::default();
            let mut guard = s.state.lock().unwrap_or_else(|p| p.into_inner());
            guard.update_stream_preserve_created = true;
            guard.next_sequence = 1;
            drop(guard);
            s
        }

        pub fn set_connection_error(&self, err: Option<JetStreamError>) {
            self.state
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .connection_error = err;
        }

        pub fn fail_stream_lookup(&self, stream: &str, err: JetStreamError) {
            self.state
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .stream_lookup_error
                .insert(stream.to_string(), err);
        }

        pub fn fail_consumer_lookup(&self, stream: &str, consumer: &str, err: JetStreamError) {
            self.state
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .consumer_lookup_error
                .insert((stream.to_string(), consumer.to_string()), err);
        }

        pub fn fail_raw_lookup(&self, err: Option<JetStreamError>) {
            self.state
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .raw_lookup_error = err;
        }

        pub fn set_publish_error(&self, err: Option<JetStreamError>) {
            self.state
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .publish_error = err;
        }

        pub fn set_update_consumer_error(&self, err: Option<JetStreamError>) {
            self.state
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .update_consumer_error = err;
        }

        pub fn set_update_consumer_stale_response(&self, stale: bool) {
            self.state
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .update_consumer_stale_response = stale;
        }

        pub fn set_update_consumer_ignore_max_deliver(&self, ignore: bool) {
            self.state
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .update_consumer_ignore_max_deliver = ignore;
        }

        /// Seed a live-shaped NATS 2.10+/2.15 consumer fixture including
        /// server-populated fields (`name`, `ack_wait`, `max_waiting`, and
        /// optional `filter_subjects` list representation).
        pub fn seed_live_consumer(
            &self,
            stream: &str,
            name: &str,
            subject: &str,
            use_filter_subjects_list: bool,
            max_deliver: i64,
            num_pending: u64,
        ) {
            let (filter_subject, filter_subjects) = if use_filter_subjects_list {
                (String::new(), vec![subject.to_string()])
            } else {
                (subject.to_string(), Vec::new())
            };
            self.state
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .consumers
                .insert(
                    (stream.to_string(), name.to_string()),
                    ConsumerState {
                        config: consumer::Config {
                            durable_name: Some(name.to_string()),
                            name: Some(name.to_string()),
                            filter_subject,
                            filter_subjects,
                            ack_policy: AckPolicy::Explicit,
                            deliver_policy: DeliverPolicy::All,
                            ack_wait: Duration::from_secs(30),
                            max_deliver,
                            max_ack_pending: 32,
                            max_waiting: 512,
                            ..Default::default()
                        },
                        num_pending,
                        num_ack_pending: 0,
                        num_waiting: 0,
                    },
                );
        }

        pub fn consumer_max_deliver(&self, stream: &str, name: &str) -> Option<i64> {
            self.state
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .consumers
                .get(&(stream.to_string(), name.to_string()))
                .map(|c| c.config.max_deliver)
        }

        pub fn set_update_stream_preserve_created(&self, preserve: bool) {
            self.state
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .update_stream_preserve_created = preserve;
        }

        pub fn seed_stream(&self, config: stream::Config, created_nanos: i128) {
            let name = config.name.clone();
            self.state
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .streams
                .insert(
                    name,
                    StreamState {
                        config,
                        created_nanos,
                    },
                );
        }

        pub fn seed_consumer(
            &self,
            stream: &str,
            name: &str,
            subject: &str,
            max_deliver: i64,
            num_pending: u64,
        ) {
            self.state
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .consumers
                .insert(
                    (stream.to_string(), name.to_string()),
                    ConsumerState {
                        config: consumer::Config {
                            durable_name: Some(name.to_string()),
                            filter_subject: subject.to_string(),
                            ack_policy: AckPolicy::Explicit,
                            deliver_policy: DeliverPolicy::All,
                            max_deliver,
                            max_ack_pending: 32,
                            ..Default::default()
                        },
                        num_pending,
                        num_ack_pending: 0,
                        num_waiting: 0,
                    },
                );
        }

        pub fn seed_raw_message(
            &self,
            stream: &str,
            sequence: u64,
            time_nanos: i128,
            subject: &str,
            msg_id: Option<&str>,
        ) {
            self.state
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .raw_messages
                .insert(
                    (stream.to_string(), sequence),
                    RawStreamMsg {
                        sequence,
                        time_nanos,
                        subject: subject.to_string(),
                        msg_id: msg_id.map(str::to_string),
                    },
                );
        }

        pub fn push_pull(&self, reply: Result<Option<ScriptedDeliverySpec>, JetStreamError>) {
            self.state
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .pull_queue
                .push_back(reply);
        }

        pub fn ack_actions(&self) -> Vec<AckAction> {
            self.state
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .ack_actions
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .clone()
        }

        pub fn published(&self) -> Vec<PublishRequest> {
            self.state
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .published
                .iter()
                .map(|(_, req)| req.clone())
                .collect()
        }

        pub fn pull_calls(&self) -> Vec<(String, String, Duration)> {
            self.state
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .pull_calls
                .clone()
        }

        pub fn has_consumer(&self, stream: &str, name: &str) -> bool {
            self.state
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .consumers
                .contains_key(&(stream.to_string(), name.to_string()))
        }
    }

    impl JetStreamDriver for ScriptedJetStreamDriver {
        fn pull_one(
            &self,
            stream: &str,
            consumer: &str,
            wait: Duration,
            session_identity: &Arc<()>,
        ) -> Result<Option<Delivery>, JetStreamError> {
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            state
                .pull_calls
                .push((stream.to_string(), consumer.to_string(), wait));
            if let Some(err) = state.stream_lookup_error.get(stream) {
                return Err(err.clone());
            }
            if let Some(err) = state
                .consumer_lookup_error
                .get(&(stream.to_string(), consumer.to_string()))
            {
                return Err(err.clone());
            }
            let Some(next) = state.pull_queue.pop_front() else {
                return Ok(None);
            };
            match next? {
                None => Ok(None),
                Some(spec) => {
                    let info = if spec.metadata_error {
                        Err(failed("delivery metadata"))
                    } else {
                        Ok(DeliveryMetadata {
                            delivered: spec.delivered,
                            stream_sequence: spec.stream_sequence,
                            stream: spec.stream,
                            consumer: spec.consumer,
                            published_nanos: spec.published_nanos,
                        })
                    };
                    let ops: Arc<dyn DeliveryOps> = Arc::new(ScriptedDeliveryOps {
                        actions: Arc::clone(&state.ack_actions),
                        ack_error: spec.ack_error,
                        double_ack_error: spec.double_ack_error,
                    });
                    Ok(Some(Delivery {
                        subject: spec.subject,
                        payload: spec.payload,
                        ack_wait: spec.ack_wait,
                        session_identity: Arc::clone(session_identity),
                        info,
                        ops,
                    }))
                }
            }
        }

        fn original_raw_message(
            &self,
            stream: &str,
            sequence: u64,
        ) -> Result<Option<RawStreamMsg>, JetStreamError> {
            let state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(err) = state.stream_lookup_error.get(stream) {
                return Err(err.clone());
            }
            if let Some(err) = &state.raw_lookup_error {
                return Err(err.clone());
            }
            Ok(state
                .raw_messages
                .get(&(stream.to_string(), sequence))
                .cloned())
        }

        fn check_connection(&self) -> Result<(), JetStreamError> {
            let state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(err) = &state.connection_error {
                return Err(err.clone());
            }
            Ok(())
        }

        fn check_stream(&self, name: &str) -> Result<(), JetStreamError> {
            let state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            if state.streams.contains_key(name) {
                Ok(())
            } else {
                Err(failed(&format!("stream readiness for {name}")))
            }
        }

        fn get_or_create_stream(
            &self,
            desired: stream::Config,
        ) -> Result<StreamState, JetStreamError> {
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            let name = desired.name.clone();
            if let Some(existing) = state.streams.get(&name) {
                return Ok(existing.clone());
            }
            let entry = StreamState {
                config: desired,
                created_nanos: 100,
            };
            state.streams.insert(name, entry.clone());
            Ok(entry)
        }

        fn update_stream(&self, config: stream::Config) -> Result<StreamState, JetStreamError> {
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            let name = config.name.clone();
            let preserve = state.update_stream_preserve_created;
            let entry = state
                .streams
                .get_mut(&name)
                .ok_or_else(|| failed("updating task notification retention"))?;
            entry.config = config;
            if !preserve {
                entry.created_nanos += 1;
            }
            Ok(entry.clone())
        }

        fn get_stream_info(&self, name: &str) -> Result<StreamState, JetStreamError> {
            let state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            state
                .streams
                .get(name)
                .cloned()
                .ok_or_else(|| failed("reading installed task retention"))
        }

        fn consumer_names(&self, stream: &str) -> Result<Vec<String>, JetStreamError> {
            let state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            Ok(state
                .consumers
                .keys()
                .filter(|(s, _)| s == stream)
                .map(|(_, c)| c.clone())
                .collect())
        }

        fn consumer_info(&self, stream: &str, name: &str) -> Result<ConsumerState, JetStreamError> {
            let state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            state
                .consumers
                .get(&(stream.to_string(), name.to_string()))
                .cloned()
                .ok_or_else(|| failed(&format!("retiring consumer {name}")))
        }

        fn get_or_create_consumer(
            &self,
            stream: &str,
            name: &str,
            cfg: pull::Config,
        ) -> Result<ConsumerState, JetStreamError> {
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            let key = (stream.to_string(), name.to_string());
            if let Some(existing) = state.consumers.get(&key) {
                return Ok(existing.clone());
            }
            let created = ConsumerState {
                config: consumer::Config {
                    durable_name: cfg.durable_name,
                    filter_subject: cfg.filter_subject,
                    ack_policy: cfg.ack_policy,
                    deliver_policy: cfg.deliver_policy,
                    max_deliver: cfg.max_deliver,
                    max_ack_pending: cfg.max_ack_pending,
                    ..Default::default()
                },
                num_pending: 0,
                num_ack_pending: 0,
                num_waiting: 0,
            };
            state.consumers.insert(key, created.clone());
            Ok(created)
        }

        fn update_consumer(
            &self,
            stream: &str,
            cfg: consumer::Config,
        ) -> Result<ConsumerState, JetStreamError> {
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(err) = &state.update_consumer_error {
                return Err(err.clone());
            }
            let stale_response = state.update_consumer_stale_response;
            let ignore_max_deliver = state.update_consumer_ignore_max_deliver;
            let name = cfg.durable_name.clone().unwrap_or_default();
            let key = (stream.to_string(), name);
            let entry = state
                .consumers
                .get_mut(&key)
                .ok_or_else(|| failed("update task delivery limit"))?;
            let previous = entry.clone();
            let mut next_cfg = cfg;
            if ignore_max_deliver {
                next_cfg.max_deliver = previous.config.max_deliver;
            }
            entry.config = next_cfg;
            if stale_response {
                Ok(previous)
            } else {
                Ok(entry.clone())
            }
        }

        fn delete_consumer(&self, stream: &str, name: &str) -> Result<(), JetStreamError> {
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            state
                .consumers
                .remove(&(stream.to_string(), name.to_string()))
                .ok_or_else(|| failed(&format!("retiring consumer {name}")))?;
            Ok(())
        }

        fn publish(&self, request: PublishRequest) -> Result<PublishReceipt, JetStreamError> {
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(err) = &state.publish_error {
                return Err(err.clone());
            }
            let seq = state.next_sequence;
            state.next_sequence += 1;
            let stream = request.stream.clone();
            state.published.push((seq, request));
            Ok(PublishReceipt {
                stream,
                sequence: seq,
            })
        }

        fn list_subject_messages(
            &self,
            stream: &str,
            subject: &str,
            limit: usize,
        ) -> Result<Vec<StoredMessage>, JetStreamError> {
            let state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(err) = state.stream_lookup_error.get(stream) {
                return Err(err.clone());
            }
            Ok(state
                .published
                .iter()
                .filter(|(_, req)| req.stream == stream && req.subject == subject)
                .take(limit)
                .map(|(seq, req)| StoredMessage {
                    sequence: *seq,
                    subject: req.subject.clone(),
                    payload: req.payload.clone(),
                    published_nanos: i128::from(*seq) * 1_000_000_000,
                })
                .collect())
        }
    }
}

#[cfg(test)]
#[path = "jetstream_driver_offline_tests.rs"]
mod offline_driver_tests;
