//! Live NATS 2.15.3 JetStream broker driver (`BrokerHarness`) and consumer test-double
//! adapter (`LiveNatsConsumerHarness`) for Release-Candidate external integration tests.

use crate::boot::jetstream_relay::Publisher;
use crate::boot::jetstream_worker::WorkerDelivery;
use crate::boot::rc_consumer_harness::{
    execute_claimed_worker_turn, execute_review_directive, settle_cancelled_claim,
    verify_workspace_target_in_db, BroadcastDirective, ConsumerTranscriptEntry, ReviewDirective,
    ReviewStepReceipt, TaskDirective, TaskStepReceipt, TranscriptDisposition,
};
use crate::boot::rc_db_driver::{DbTestDriver, RcSmokeTarget};
use crate::boot::{rc_kernel_verifier, DatabaseSessionFactory};
use crate::io_client::task_notification::{DeliveryReply, TaskPull};
use crate::publication_store_adapter::PgPublicationStore;
use crate::worker_adapter::lease_to_claim;
use crate::Claim;
use forge_clients::jetstream::{
    AcknowledgeClient, ConfigureReport, ConfigureRequest, Credentials, JetStreamSession,
    PublishReceipt, PublishRequest, PullClient, PullRequest, SystemJetStream, Topology,
    RELEASE_STREAM, TASK_STREAM, WORKSPACE_STREAM,
};
use forge_core::io_client::IoClient;
use forge_work::event_delivery::consumer::TaskDeliveryOutcome;
use forge_work::event_delivery::delivery_advice::Advice;
use forge_work::event_delivery::{DeliveryEvent, DeliveryKind};
use forge_work::publication::publication::PublicationClaimPort;
use serde_json::Value;
use std::collections::{BTreeMap, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;
use uuid::Uuid;

/// Validated connection parameters for the embedded RC `nats-server` sidecar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RcNatsConfig {
    pub endpoint: String,
    pub creds_dir: PathBuf,
    pub task_max_deliver: i64,
}

impl RcNatsConfig {
    pub fn from_map(vars: &BTreeMap<String, String>) -> Result<Option<Self>, String> {
        let enabled = vars
            .get("FORGE_RC_NATS_SMOKE")
            .map(String::as_str)
            .unwrap_or("0");
        match enabled {
            "" | "0" | "false" => return Ok(None),
            "1" | "true" => {}
            other => {
                return Err(format!(
                    "FORGE_RC_NATS_SMOKE must be 0 or 1 (received `{other}`)"
                ));
            }
        }
        let endpoint = vars
            .get("FORGE_RC_NATS_URL")
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "FORGE_RC_NATS_SMOKE=1 requires FORGE_RC_NATS_URL".to_string())?;
        if !endpoint.starts_with("nats://127.0.0.1:") && !endpoint.starts_with("nats://localhost:")
        {
            return Err(format!(
                "FORGE_RC_NATS_URL (`{endpoint}`) must target Pod-local loopback nats://"
            ));
        }
        let creds_raw = vars
            .get("FORGE_RC_NATS_CREDS_DIR")
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "FORGE_RC_NATS_SMOKE=1 requires FORGE_RC_NATS_CREDS_DIR".to_string())?;
        if !creds_raw.starts_with('/') {
            return Err(format!(
                "FORGE_RC_NATS_CREDS_DIR (`{creds_raw}`) must be an absolute directory path"
            ));
        }
        let task_max_deliver = match vars.get("FORGE_RC_TASK_MAX_DELIVER").map(|s| s.trim()) {
            None | Some("") => 2,
            Some(raw) => raw
                .parse::<i64>()
                .ok()
                .filter(|n| (2..=100).contains(n))
                .ok_or_else(|| format!("invalid FORGE_RC_TASK_MAX_DELIVER `{raw}`"))?,
        };
        Ok(Some(Self {
            endpoint: endpoint.to_string(),
            creds_dir: PathBuf::from(creds_raw),
            task_max_deliver,
        }))
    }

    pub fn from_env_fail_closed() -> Option<Self> {
        let keys = [
            "FORGE_RC_NATS_SMOKE",
            "FORGE_RC_NATS_URL",
            "FORGE_RC_NATS_CREDS_DIR",
            "FORGE_RC_TASK_MAX_DELIVER",
        ];
        let mut map = BTreeMap::new();
        for key in keys {
            if let Ok(val) = std::env::var(key) {
                map.insert(key.to_string(), val);
            }
        }
        Self::from_map(&map)
            .unwrap_or_else(|err| panic!("RC NATS smoke configuration error: {err}"))
    }

    pub fn load_credentials(&self, account_dir: &str) -> Result<Credentials, String> {
        let dir = self.creds_dir.join(account_dir);
        read_credential_pair(&dir, account_dir)
    }
}

fn read_credential_pair(dir: &Path, expected_user: &str) -> Result<Credentials, String> {
    let username = fs::read_to_string(dir.join("username"))
        .map_err(|e| format!("read {}/username: {e}", dir.display()))?
        .trim()
        .to_string();
    let password = fs::read_to_string(dir.join("password"))
        .map_err(|e| format!("read {}/password: {e}", dir.display()))?
        .trim()
        .to_string();
    if username != expected_user || password.is_empty() || password.len() > 1024 {
        return Err(format!(
            "invalid NATS credential pair for `{expected_user}` under {}",
            dir.display()
        ));
    }
    Ok(Credentials { username, password })
}

/// Live NATS JetStream topology and multi-account session manager for RC smoke tests.
pub struct BrokerHarness {
    config: RcNatsConfig,
    pub report: ConfigureReport,
    pub publisher: JetStreamSession,
}

impl BrokerHarness {
    /// Provision all 4 production JetStream streams via `admin` and open verified `publisher`.
    pub fn connect_and_configure(config: RcNatsConfig) -> Result<Self, String> {
        let admin_creds = config.load_credentials("admin")?;
        let report = SystemJetStream
            .execute(ConfigureRequest {
                endpoint: config.endpoint.clone(),
                credentials: admin_creds,
                topology: Topology {
                    guardian_streams: false,
                    task_max_bytes: 16 * 1024 * 1024,
                    task_max_deliver: Some(config.task_max_deliver),
                    task_max_age: Duration::from_secs(3600),
                    release_max_bytes: 8 * 1024 * 1024,
                    release_max_age: Duration::from_secs(3600),
                    task_pools: vec![
                        "codex-primary".into(),
                        "codex-author".into(),
                        "agy-primary".into(),
                        "grok-primary".into(),
                        "muse-primary".into(),
                    ],
                    retire_empty_task_consumers: Vec::new(),
                    release_consumers: vec![
                        "portal".into(),
                        "mcp".into(),
                        "source-agent".into(),
                        "ci".into(),
                        "pg-proxy".into(),
                    ],
                    workspace_consumers: vec![
                        "codex".into(),
                        "agy".into(),
                        "grok".into(),
                        "muse".into(),
                    ],
                },
            })
            .map_err(|e| format!("configure JetStream topology: {e}"))?;

        let publisher = JetStreamSession::connect(
            &config.endpoint,
            config.load_credentials("publisher")?,
            "_INBOX.FORGE.PUBLISHER",
        )
        .map_err(|e| format!("connect NATS publisher: {e}"))?;
        publisher
            .check_streams()
            .map_err(|e| format!("publisher check_streams: {e}"))?;

        Ok(Self {
            config,
            report,
            publisher,
        })
    }

    pub fn publisher_adapter(&self) -> Publisher<'_> {
        Publisher(&self.publisher)
    }

    pub fn publish_event(
        &self,
        event: &DeliveryEvent,
    ) -> Result<forge_work::event_delivery::PublishReceipt, String> {
        self.publisher_adapter()
            .execute(event.clone())
            .map_err(|e| e.to_string())
    }

    pub fn publish_direct(&self, request: PublishRequest) -> Result<PublishReceipt, String> {
        self.publisher.execute(request).map_err(|e| e.to_string())
    }

    pub fn open_worker_session(&self) -> Result<JetStreamSession, String> {
        JetStreamSession::connect(
            &self.config.endpoint,
            self.config.load_credentials("worker")?,
            "_INBOX.FORGE.WORKER",
        )
        .map_err(|e| format!("connect NATS worker: {e}"))
    }

    pub fn open_workspace_session(&self, agent: &str) -> Result<JetStreamSession, String> {
        let account = format!("workspace-{agent}");
        let inbox = format!("_INBOX.FORGE.WORKSPACE.{}", agent.to_ascii_uppercase());
        JetStreamSession::connect(
            &self.config.endpoint,
            self.config.load_credentials(&account)?,
            &inbox,
        )
        .map_err(|e| format!("connect NATS {account}: {e}"))
    }

    pub fn open_release_session(&self, role: &str) -> Result<JetStreamSession, String> {
        let account = format!("release-{role}");
        let inbox = format!("_INBOX.FORGE.RELEASE.{}", role.to_ascii_uppercase());
        JetStreamSession::connect(
            &self.config.endpoint,
            self.config.load_credentials(&account)?,
            &inbox,
        )
        .map_err(|e| format!("connect NATS {account}: {e}"))
    }
}

/// Live NATS JetStream consumer test-double harness driving real `JetStreamSession` pulls
/// and real PostgreSQL worker/review/workspace state mutations.
pub struct LiveNatsConsumerHarness {
    target: RcSmokeTarget,
    worker_session: JetStreamSession,
    workspace_sessions: BTreeMap<String, JetStreamSession>,
    release_sessions: BTreeMap<String, JetStreamSession>,
    worker_id: String,
    incarnation: Uuid,
    kernel_assertions: bool,
    task_scripts: BTreeMap<String, VecDeque<TaskDirective>>,
    review_scripts: VecDeque<ReviewDirective>,
    broadcast_scripts: BTreeMap<(String, String), VecDeque<BroadcastDirective>>,
    transcript: Vec<ConsumerTranscriptEntry>,
}

impl LiveNatsConsumerHarness {
    pub fn connect(
        db: &DbTestDriver,
        broker: &BrokerHarness,
        worker_id: impl Into<String>,
        incarnation: Uuid,
    ) -> Result<Self, String> {
        let worker_session = broker.open_worker_session()?;
        let mut workspace_sessions = BTreeMap::new();
        for agent in ["codex", "agy", "grok", "muse"] {
            workspace_sessions.insert(agent.into(), broker.open_workspace_session(agent)?);
        }
        let mut release_sessions = BTreeMap::new();
        for role in ["portal", "mcp", "source-agent", "ci", "pg-proxy"] {
            release_sessions.insert(role.into(), broker.open_release_session(role)?);
        }
        Ok(Self {
            target: db.target().clone(),
            worker_session,
            workspace_sessions,
            release_sessions,
            worker_id: worker_id.into(),
            incarnation,
            kernel_assertions: false,
            task_scripts: BTreeMap::new(),
            review_scripts: VecDeque::new(),
            broadcast_scripts: BTreeMap::new(),
            transcript: Vec::new(),
        })
    }

    /// Enable automatic Slice 2B `PgKernelStore` state-machine assertions after each live step.
    pub fn with_kernel_assertions(mut self, enabled: bool) -> Self {
        self.kernel_assertions = enabled;
        self
    }

    pub fn transcript(&self) -> &[ConsumerTranscriptEntry] {
        &self.transcript
    }

    pub fn script_task(&mut self, profile: &str, directive: TaskDirective) {
        self.task_scripts
            .entry(profile.to_string())
            .or_default()
            .push_back(directive);
    }

    pub fn script_review(&mut self, directive: ReviewDirective) {
        self.review_scripts.push_back(directive);
    }

    pub fn script_workspace(&mut self, agent: &str, directive: BroadcastDirective) {
        self.broadcast_scripts
            .entry((WORKSPACE_STREAM.into(), agent.to_string()))
            .or_default()
            .push_back(directive);
    }

    pub fn script_release(&mut self, role: &str, directive: BroadcastDirective) {
        self.broadcast_scripts
            .entry((RELEASE_STREAM.into(), role.to_string()))
            .or_default()
            .push_back(directive);
    }

    pub fn step_task(
        &mut self,
        broker: &BrokerHarness,
        profile: &str,
    ) -> Result<Option<TaskStepReceipt>, String> {
        let directive = self
            .task_scripts
            .get_mut(profile)
            .and_then(VecDeque::pop_front)
            .ok_or_else(|| format!("no scripted TaskDirective queued for `{profile}`"))?;

        match directive {
            TaskDirective::SendInProgressThenNak { retry_after } => {
                let Some(msg) =
                    TaskPull::pull(&self.worker_session, profile, Duration::from_millis(500))
                        .map_err(|e| e.to_string())?
                else {
                    return Ok(None);
                };
                let ev = DeliveryEvent::from_payload(msg.payload()).ok();
                let count = msg.delivery_count().map_err(|e| e.to_string())?;
                msg.execute(DeliveryReply::Advise(Advice::InProgress))
                    .map_err(|e| e.to_string())?;
                msg.execute(DeliveryReply::Advise(Advice::RetryAfter(retry_after)))
                    .map_err(|e| e.to_string())?;
                let disp = TranscriptDisposition::InProgressThenNaked;
                self.transcript.push(ConsumerTranscriptEntry {
                    consumer_group: TASK_STREAM.into(),
                    consumer_name: profile.to_string(),
                    subject: msg.subject().to_string(),
                    event_id: ev.map(|e| e.event_id),
                    delivery_count: count,
                    disposition: disp.clone(),
                });
                Ok(Some(TaskStepReceipt {
                    claim: None,
                    reconciliation_receipt_id: None,
                    review_id: None,
                    disposition: disp,
                }))
            }
            TaskDirective::NakForPoisonExhaustion { retry_after } => {
                let Some(msg) =
                    TaskPull::pull(&self.worker_session, profile, Duration::from_millis(500))
                        .map_err(|e| e.to_string())?
                else {
                    return Ok(None);
                };
                let ev = DeliveryEvent::from_payload(msg.payload()).ok();
                let count = msg.delivery_count().map_err(|e| e.to_string())?;
                msg.execute(DeliveryReply::Advise(Advice::RetryAfter(retry_after)))
                    .map_err(|e| e.to_string())?;
                let disp = TranscriptDisposition::Naked;
                self.transcript.push(ConsumerTranscriptEntry {
                    consumer_group: TASK_STREAM.into(),
                    consumer_name: profile.to_string(),
                    subject: msg.subject().to_string(),
                    event_id: ev.map(|e| e.event_id),
                    delivery_count: count,
                    disposition: disp.clone(),
                });
                Ok(Some(TaskStepReceipt {
                    claim: None,
                    reconciliation_receipt_id: None,
                    review_id: None,
                    disposition: disp,
                }))
            }
            other => {
                let pre_fp =
                    if self.kernel_assertions && matches!(other, TaskDirective::ExpectResolved) {
                        Some(rc_kernel_verifier::tenant_kernel_fingerprint(&self.target)?)
                    } else {
                        None
                    };
                let sessions =
                    DatabaseSessionFactory::new(self.target.role_config("forge_coding_worker"));
                let fresh_worker = broker.open_worker_session()?;
                let mut delivery = WorkerDelivery::with_sessions(fresh_worker, sessions);
                let profiles = vec![profile.to_string()];
                let Some(outcome) = delivery
                    .consume_next(&self.worker_id, &self.incarnation.to_string(), &profiles)
                    .map_err(|e| e.to_string())?
                else {
                    return Ok(None);
                };
                self.finish_live_task_directive(profile, other, outcome, pre_fp)
            }
        }
    }

    fn finish_live_task_directive(
        &mut self,
        profile: &str,
        directive: TaskDirective,
        outcome: TaskDeliveryOutcome<forge_work::worker::lease::Lease>,
        pre_fp: Option<(i64, i64, i64)>,
    ) -> Result<Option<TaskStepReceipt>, String> {
        let subject = format!("forge.tasks.dispatch.{profile}");
        match (directive, outcome) {
            (
                TaskDirective::ExpectResolved,
                TaskDeliveryOutcome::Resolved {
                    acknowledgment: Ok(()),
                },
            ) => {
                if let Some(before) = pre_fp {
                    let after = rc_kernel_verifier::tenant_kernel_fingerprint(&self.target)?;
                    if before != after {
                        return Err(format!(
                            "live ExpectResolved mutated kernel state: {before:?} -> {after:?}"
                        ));
                    }
                }
                let disp = TranscriptDisposition::ResolvedNoOp;
                self.transcript.push(ConsumerTranscriptEntry {
                    consumer_group: TASK_STREAM.into(),
                    consumer_name: profile.to_string(),
                    subject,
                    event_id: None,
                    delivery_count: 1,
                    disposition: disp.clone(),
                });
                Ok(Some(TaskStepReceipt {
                    claim: None,
                    reconciliation_receipt_id: None,
                    review_id: None,
                    disposition: disp,
                }))
            }
            (
                TaskDirective::ClaimOnly,
                TaskDeliveryOutcome::Acquired {
                    lease,
                    acknowledgment: Ok(()),
                },
            ) => {
                let claim = lease_to_claim(&lease).map_err(|e| e.to_string())?;
                if self.kernel_assertions {
                    rc_kernel_verifier::assert_claimed_lease(&self.target, &claim)?;
                }
                let disp = TranscriptDisposition::ClaimedRunning {
                    attempt_id: claim.attempt_id,
                };
                self.transcript.push(ConsumerTranscriptEntry {
                    consumer_group: TASK_STREAM.into(),
                    consumer_name: profile.to_string(),
                    subject,
                    event_id: None,
                    delivery_count: 1,
                    disposition: disp.clone(),
                });
                Ok(Some(TaskStepReceipt {
                    claim: Some(claim),
                    reconciliation_receipt_id: None,
                    review_id: None,
                    disposition: disp,
                }))
            }
            (
                TaskDirective::ClaimAndComplete {
                    result_text,
                    workspace_digest,
                    queue_review,
                },
                TaskDeliveryOutcome::Acquired {
                    lease,
                    acknowledgment: Ok(()),
                },
            ) => {
                let claim = lease_to_claim(&lease).map_err(|e| e.to_string())?;
                if self.kernel_assertions {
                    rc_kernel_verifier::assert_claimed_lease(&self.target, &claim)?;
                }
                let (receipt_id, review_id) = execute_claimed_worker_turn(
                    &self.target,
                    &claim,
                    &result_text,
                    &workspace_digest,
                    queue_review,
                )?;
                if self.kernel_assertions {
                    rc_kernel_verifier::assert_worker_published(&self.target, &claim, review_id)?;
                }
                let disp = TranscriptDisposition::ClaimedAndPublished {
                    attempt_id: claim.attempt_id,
                    reconciliation_receipt_id: receipt_id,
                    review_id,
                };
                self.transcript.push(ConsumerTranscriptEntry {
                    consumer_group: TASK_STREAM.into(),
                    consumer_name: profile.to_string(),
                    subject,
                    event_id: None,
                    delivery_count: 1,
                    disposition: disp.clone(),
                });
                Ok(Some(TaskStepReceipt {
                    claim: Some(claim),
                    reconciliation_receipt_id: Some(receipt_id),
                    review_id,
                    disposition: disp,
                }))
            }
            (_, other) => Err(format!(
                "unexpected live NATS TaskDeliveryOutcome: {other:?}"
            )),
        }
    }

    pub fn settle_cancelled(&self, claim: &Claim) -> Result<(), String> {
        settle_cancelled_claim(&self.target, claim)?;
        if self.kernel_assertions {
            rc_kernel_verifier::assert_cancelled_settled(&self.target, claim)?;
        }
        Ok(())
    }

    pub fn step_review(&mut self) -> Result<Option<ReviewStepReceipt>, String> {
        let directive = self
            .review_scripts
            .pop_front()
            .ok_or_else(|| "no scripted ReviewDirective queued".to_string())?;
        let Some((receipt, expected_findings)) =
            execute_review_directive(&self.target, "rc-nats-double-reviewer", directive)?
        else {
            return Ok(None);
        };
        if self.kernel_assertions {
            rc_kernel_verifier::assert_review_finished(&self.target, &receipt, &expected_findings)?;
        }
        let open_findings = expected_findings.len();
        self.transcript.push(ConsumerTranscriptEntry {
            consumer_group: "FORGE_REVIEWS".into(),
            consumer_name: "rc-nats-double-reviewer".into(),
            subject: "forge.reviews.local".into(),
            event_id: Some(receipt.review_id),
            delivery_count: 1,
            disposition: TranscriptDisposition::ReviewFinished {
                review_id: receipt.review_id,
                open_findings,
            },
        });
        Ok(Some(receipt))
    }

    pub fn claim_publication(&self) -> Result<Option<Value>, String> {
        PgPublicationStore::new(self.target.role_config("forge_coding_reconciler"))
            .publication_claim("rc-nats-double-publisher")
            .map_err(|e| format!("publication_claim: {e:?}"))
    }

    pub fn step_workspace(&mut self, agent: &str) -> Result<Option<DeliveryEvent>, String> {
        self.step_live_broadcast(WORKSPACE_STREAM, agent)
    }

    pub fn step_release(&mut self, role: &str) -> Result<Option<DeliveryEvent>, String> {
        self.step_live_broadcast(RELEASE_STREAM, role)
    }

    fn step_live_broadcast(
        &mut self,
        stream: &'static str,
        consumer: &str,
    ) -> Result<Option<DeliveryEvent>, String> {
        let session = if stream == WORKSPACE_STREAM {
            self.workspace_sessions
                .get(consumer)
                .ok_or_else(|| format!("unknown workspace agent `{consumer}`"))?
        } else {
            self.release_sessions
                .get(consumer)
                .ok_or_else(|| format!("unknown release role `{consumer}`"))?
        };
        let Some(delivery) = PullClient(session)
            .execute(PullRequest {
                stream,
                consumer: consumer.to_string(),
                wait: Duration::from_millis(500),
            })
            .map_err(|e| e.to_string())?
        else {
            return Ok(None);
        };
        let deliveries = delivery.delivery_count().map_err(|e| e.to_string())?;
        let event = DeliveryEvent::from_payload(delivery.payload()).map_err(|e| e.to_string())?;
        let ack = AcknowledgeClient {
            session,
            delivery: &delivery,
        };

        let key = (stream.to_string(), consumer.to_string());
        let directive = self
            .broadcast_scripts
            .get(&key)
            .and_then(|q| q.front())
            .cloned()
            .unwrap_or(BroadcastDirective::ObserveAndAck);

        match directive {
            BroadcastDirective::NakOnceThenAck { retry_after } if deliveries == 1 => {
                ack.retry_after(retry_after).map_err(|e| e.to_string())?;
                self.transcript.push(ConsumerTranscriptEntry {
                    consumer_group: stream.to_string(),
                    consumer_name: consumer.to_string(),
                    subject: delivery.subject().to_string(),
                    event_id: Some(event.event_id),
                    delivery_count: deliveries,
                    disposition: TranscriptDisposition::Naked,
                });
                return Ok(Some(event));
            }
            BroadcastDirective::AcquireWorkspaceTargetAndAck { expected_revision } => {
                if !matches!(event.kind, DeliveryKind::WorkspaceWake { .. }) {
                    return Err("expected WorkspaceWake payload on FORGE_WORKSPACES".into());
                }
                verify_workspace_target_in_db(&self.target, consumer, &expected_revision)?;
            }
            BroadcastDirective::ObserveAndAck | BroadcastDirective::NakOnceThenAck { .. } => {}
        }

        if let Some(q) = self.broadcast_scripts.get_mut(&key) {
            let _ = q.pop_front();
        }
        ack.execute(()).map_err(|e| e.to_string())?;
        self.transcript.push(ConsumerTranscriptEntry {
            consumer_group: stream.to_string(),
            consumer_name: consumer.to_string(),
            subject: delivery.subject().to_string(),
            event_id: Some(event.event_id),
            delivery_count: deliveries,
            disposition: TranscriptDisposition::BroadcastAcked,
        });
        Ok(Some(event))
    }

    /// Prove `nats-server.conf` ACLs deny `worker` publishing to `forge.tasks.dispatch.*`
    /// and deny `workspace-grok` pulling `FORGE_WORKSPACES.codex`.
    pub fn verify_broker_acl_fences(&self) -> Result<(), String> {
        let illegal_worker_pub = self.worker_session.execute(PublishRequest {
            stream: TASK_STREAM.into(),
            subject: "forge.tasks.dispatch.grok-primary".into(),
            message_id: Uuid::new_v4().to_string(),
            payload: b"{}".to_vec(),
        });
        if illegal_worker_pub.is_ok() {
            return Err("NATS worker account was permitted to publish to FORGE_TASKS".into());
        }

        let grok_ws = self
            .workspace_sessions
            .get("grok")
            .ok_or_else(|| "missing grok workspace session".to_string())?;
        let cross_agent_pull = PullClient(grok_ws).execute(PullRequest {
            stream: WORKSPACE_STREAM,
            consumer: "codex".into(),
            wait: Duration::from_millis(200),
        });
        if cross_agent_pull.is_ok() {
            return Err("workspace-grok was permitted to pull FORGE_WORKSPACES.codex".into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rc_nats_config_parses_loopback_and_rejects_remote_or_missing_paths_fail_closed() {
        assert_eq!(RcNatsConfig::from_map(&BTreeMap::new()), Ok(None));
        assert!(RcNatsConfig::from_map(&BTreeMap::from([(
            "FORGE_RC_NATS_SMOKE".into(),
            "1".into()
        )]))
        .is_err());
        assert!(RcNatsConfig::from_map(&BTreeMap::from([
            ("FORGE_RC_NATS_SMOKE".into(), "1".into()),
            (
                "FORGE_RC_NATS_URL".into(),
                "nats://forge-jetstream.cicd.svc.cluster.local:4222".into()
            ),
            (
                "FORGE_RC_NATS_CREDS_DIR".into(),
                "/run/forge-rc-nats-creds".into()
            ),
        ]))
        .is_err());

        let valid = RcNatsConfig::from_map(&BTreeMap::from([
            ("FORGE_RC_NATS_SMOKE".into(), "1".into()),
            ("FORGE_RC_NATS_URL".into(), "nats://127.0.0.1:4222".into()),
            (
                "FORGE_RC_NATS_CREDS_DIR".into(),
                "/run/forge-rc-nats-creds".into(),
            ),
            ("FORGE_RC_TASK_MAX_DELIVER".into(), "2".into()),
        ]))
        .unwrap()
        .unwrap();
        assert_eq!(valid.endpoint, "nats://127.0.0.1:4222");
        assert_eq!(valid.task_max_deliver, 2);
    }
}
