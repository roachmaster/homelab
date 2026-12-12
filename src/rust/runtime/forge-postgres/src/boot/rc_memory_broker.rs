//! Deterministic in-memory JetStream broker double (`MemoryBrokerDouble`) for offline and
//! DB-only `ConsumerDoubleHarness` Release-Candidate tests.
//!
//! Emulates `FORGE_TASKS`, `FORGE_TASK_ADVISORIES`, `FORGE_WORKSPACES`, and `FORGE_RELEASES`,
//! including `Nats-Msg-Id` deduplication, `+WPI` (`Advice::InProgress`) tracking, `-NAK`
//! redelivery, and `$JS.EVENT.ADVISORY.CONSUMER.MAX_DELIVERIES` synthesis at `max_deliver`.

use crate::boot::delivery_advisory::{AdvisoryDelivery, AdvisoryPull};
use crate::io_client::task_notification::{DeliveryReply, TaskNotification, TaskPull};
use forge_core::io_client::IoClient;
use forge_work::event_delivery::delivery_advice::Advice;
use forge_work::event_delivery::{
    DeliveryError, DeliveryEvent, PublishReceipt as BrokerPublishReceipt, RELEASE_STREAM,
    TASK_STREAM, WORKSPACE_STREAM,
};
use serde_json::json;
use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Clone, Debug)]
struct StoredBrokerMsg {
    sequence: u64,
    subject: String,
    message_id: String,
    payload: Vec<u8>,
    deliveries: i64,
    acked: bool,
    in_progress_count: usize,
}

#[derive(Clone, Debug)]
struct StoredAdvisoryMsg {
    pool: String,
    stream_seq: u64,
    deliveries: i64,
    advisory_id: String,
    acked: bool,
}

#[derive(Default)]
struct MemoryBrokerState {
    next_seq: BTreeMap<String, u64>,
    dedup_ids: BTreeMap<(String, String), u64>,
    tasks: BTreeMap<String, Vec<StoredBrokerMsg>>,
    advisories: VecDeque<StoredAdvisoryMsg>,
    broadcasts: BTreeMap<(String, String), Vec<StoredBrokerMsg>>,
    task_max_deliver: i64,
}

/// Deterministic in-memory JetStream double supporting `OutboxRelay`, `WorkerDelivery`,
/// `consume_advisory`, `Nats-Msg-Id` deduplication, and `max_deliver` advisory generation.
#[derive(Clone)]
pub struct MemoryBrokerDouble {
    state: Arc<Mutex<MemoryBrokerState>>,
    workspace_consumers: Vec<String>,
    release_consumers: Vec<String>,
}

impl MemoryBrokerDouble {
    pub fn new(
        task_max_deliver: i64,
        workspace_consumers: Vec<String>,
        release_consumers: Vec<String>,
    ) -> Self {
        Self {
            state: Arc::new(Mutex::new(MemoryBrokerState {
                task_max_deliver: task_max_deliver.max(1),
                ..Default::default()
            })),
            workspace_consumers,
            release_consumers,
        }
    }

    pub fn publish_raw(
        &self,
        stream: &str,
        subject: &str,
        message_id: &str,
        payload: Vec<u8>,
    ) -> Result<BrokerPublishReceipt, DeliveryError> {
        let mut s = self.state.lock().unwrap_or_else(|p| p.into_inner());
        let dedup_key = (stream.to_string(), message_id.to_string());
        if let Some(&existing_seq) = s.dedup_ids.get(&dedup_key) {
            return Ok(BrokerPublishReceipt {
                stream: stream.to_string(),
                sequence: existing_seq,
            });
        }
        let seq_slot = s.next_seq.entry(stream.to_string()).or_insert(0);
        *seq_slot += 1;
        let sequence = *seq_slot;
        s.dedup_ids.insert(dedup_key, sequence);

        let msg = StoredBrokerMsg {
            sequence,
            subject: subject.to_string(),
            message_id: message_id.to_string(),
            payload,
            deliveries: 0,
            acked: false,
            in_progress_count: 0,
        };

        match stream {
            TASK_STREAM => {
                let pool = subject
                    .strip_prefix("forge.tasks.dispatch.")
                    .ok_or(DeliveryError::InvalidEvent("invalid task subject"))?;
                s.tasks.entry(pool.to_string()).or_default().push(msg);
            }
            WORKSPACE_STREAM => {
                for agent in &self.workspace_consumers {
                    s.broadcasts
                        .entry((WORKSPACE_STREAM.into(), agent.clone()))
                        .or_default()
                        .push(msg.clone());
                }
            }
            RELEASE_STREAM => {
                for role in &self.release_consumers {
                    s.broadcasts
                        .entry((RELEASE_STREAM.into(), role.clone()))
                        .or_default()
                        .push(msg.clone());
                }
            }
            _ => return Err(DeliveryError::InvalidEvent("unsupported memory stream")),
        }

        Ok(BrokerPublishReceipt {
            stream: stream.to_string(),
            sequence,
        })
    }

    pub fn pull_broadcast(
        &self,
        stream: &str,
        consumer: &str,
    ) -> Option<(String, Vec<u8>, i64, u64)> {
        let mut s = self.state.lock().unwrap_or_else(|p| p.into_inner());
        let queue = s
            .broadcasts
            .get_mut(&(stream.to_string(), consumer.to_string()))?;
        let msg = queue.iter_mut().find(|m| !m.acked)?;
        msg.deliveries += 1;
        Some((
            msg.subject.clone(),
            msg.payload.clone(),
            msg.deliveries,
            msg.sequence,
        ))
    }

    pub fn settle_broadcast(&self, stream: &str, consumer: &str, seq: u64, ack: bool) {
        let mut s = self.state.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(queue) = s
            .broadcasts
            .get_mut(&(stream.to_string(), consumer.to_string()))
        {
            if let Some(msg) = queue.iter_mut().find(|m| m.sequence == seq) {
                if ack {
                    msg.acked = true;
                }
            }
        }
    }
}

impl IoClient for MemoryBrokerDouble {
    type Request = DeliveryEvent;
    type Response = BrokerPublishReceipt;
    type Error = DeliveryError;

    fn execute(&self, event: DeliveryEvent) -> Result<BrokerPublishReceipt, DeliveryError> {
        let payload = event.to_payload()?;
        self.publish_raw(
            event.stream(),
            &event.subject(),
            &event.event_id.to_string(),
            payload,
        )
    }
}

struct MemoryTaskMsg {
    state: Arc<Mutex<MemoryBrokerState>>,
    pool: String,
    sequence: u64,
    subject: String,
    payload: Vec<u8>,
    delivered: i64,
}

impl TaskNotification for MemoryTaskMsg {
    fn subject(&self) -> &str {
        &self.subject
    }
    fn payload(&self) -> &[u8] {
        &self.payload
    }
    fn ack_wait(&self) -> Duration {
        Duration::from_secs(10)
    }
    fn delivery_count(&self) -> Result<i64, DeliveryError> {
        Ok(self.delivered)
    }
}

impl IoClient for MemoryTaskMsg {
    type Request = DeliveryReply;
    type Response = ();
    type Error = DeliveryError;

    fn execute(&self, reply: DeliveryReply) -> Result<(), DeliveryError> {
        let mut s = self.state.lock().unwrap_or_else(|p| p.into_inner());
        let max_deliver = s.task_max_deliver;
        let mut emit_advisory = None;
        if let Some(list) = s.tasks.get_mut(&self.pool) {
            if let Some(msg) = list.iter_mut().find(|m| m.sequence == self.sequence) {
                match reply {
                    DeliveryReply::Acknowledge => msg.acked = true,
                    DeliveryReply::Advise(Advice::InProgress) => {
                        msg.in_progress_count += 1;
                    }
                    DeliveryReply::Advise(Advice::RetryAfter(_)) => {
                        if msg.deliveries >= max_deliver {
                            msg.acked = true;
                            emit_advisory = Some(StoredAdvisoryMsg {
                                pool: self.pool.clone(),
                                stream_seq: msg.sequence,
                                deliveries: msg.deliveries,
                                advisory_id: format!("mem-adv-{}-{}", self.pool, msg.sequence),
                                acked: false,
                            });
                        }
                    }
                }
            }
        }
        if let Some(adv) = emit_advisory {
            s.advisories.push_back(adv);
        }
        Ok(())
    }
}

impl TaskPull for MemoryBrokerDouble {
    fn pull(
        &self,
        profile: &str,
        _wait: Duration,
    ) -> Result<Option<Box<dyn TaskNotification + '_>>, DeliveryError> {
        let mut s = self.state.lock().unwrap_or_else(|p| p.into_inner());
        let max_deliver = s.task_max_deliver;
        let Some(list) = s.tasks.get_mut(profile) else {
            return Ok(None);
        };
        let Some(msg) = list
            .iter_mut()
            .find(|m| !m.acked && m.deliveries < max_deliver)
        else {
            return Ok(None);
        };
        msg.deliveries += 1;
        Ok(Some(Box::new(MemoryTaskMsg {
            state: Arc::clone(&self.state),
            pool: profile.to_string(),
            sequence: msg.sequence,
            subject: msg.subject.clone(),
            payload: msg.payload.clone(),
            delivered: msg.deliveries,
        })))
    }
}

struct MemoryAdvisoryMsg {
    state: Arc<Mutex<MemoryBrokerState>>,
    advisory_id: String,
    subject: String,
    payload: Vec<u8>,
}

impl AdvisoryDelivery for MemoryAdvisoryMsg {
    fn subject(&self) -> &str {
        &self.subject
    }
    fn payload(&self) -> &[u8] {
        &self.payload
    }
    fn original_event(&self, pool: &str, sequence: u64) -> Result<Option<String>, DeliveryError> {
        let s = self.state.lock().unwrap_or_else(|p| p.into_inner());
        Ok(s.tasks
            .get(pool)
            .and_then(|list| list.iter().find(|m| m.sequence == sequence))
            .map(|m| m.message_id.clone()))
    }
    fn acknowledge(&self) -> Result<(), DeliveryError> {
        let mut s = self.state.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(adv) = s
            .advisories
            .iter_mut()
            .find(|a| a.advisory_id == self.advisory_id)
        {
            adv.acked = true;
        }
        Ok(())
    }
    fn retry_after(&self, _delay: Duration) -> Result<(), DeliveryError> {
        Ok(())
    }
}

impl AdvisoryPull for MemoryBrokerDouble {
    fn pull(
        &self,
        _wait: Duration,
    ) -> Result<Option<Box<dyn AdvisoryDelivery + '_>>, DeliveryError> {
        let s = self.state.lock().unwrap_or_else(|p| p.into_inner());
        let Some(adv) = s.advisories.iter().find(|a| !a.acked) else {
            return Ok(None);
        };
        let subject = format!(
            "$JS.EVENT.ADVISORY.CONSUMER.MAX_DELIVERIES.FORGE_TASKS.{}",
            adv.pool
        );
        let payload = serde_json::to_vec(&json!({
            "type": "io.nats.jetstream.advisory.v1.max_deliver",
            "stream": "FORGE_TASKS",
            "consumer": adv.pool,
            "stream_seq": adv.stream_seq,
            "deliveries": adv.deliveries,
            "id": adv.advisory_id
        }))
        .unwrap();
        Ok(Some(Box::new(MemoryAdvisoryMsg {
            state: Arc::clone(&self.state),
            advisory_id: adv.advisory_id.clone(),
            subject,
            payload,
        })))
    }
}
