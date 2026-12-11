//! Programmable Consumer Test-Double Harness (`ConsumerDoubleHarness`) for Release-Candidate
//! saga testing.
//!
//! Acts as deterministic test doubles for downstream task workers (`CodingWorker`),
//! independent peer reviewers, workspace merge-wakeup agents (`forge-workspace-control`),
//! and release-ready subscribers while executing real PostgreSQL state transitions and
//! optional Slice 2B `PgKernelStore` dual-write step assertions.

pub use crate::boot::rc_memory_broker::MemoryBrokerDouble;

use crate::boot::rc_db_driver::RcSmokeTarget;
use crate::boot::rc_kernel_verifier;
use crate::boot::task_delivery::WorkerDelivery;
use crate::boot::{register_workspace_store, DatabaseSessionFactory};
use crate::io_client::task_notification::{DeliveryReply, TaskPull};
use crate::publication_store_adapter::PgPublicationStore;
use crate::review_store::PgReviewStore;
use crate::worker_adapter::lease_to_claim;
use crate::{Claim, PgSession, ReconcilerApi, ResultManifest, StopProof, WorkerApi};
use forge_core::{bootstrap::Registry, io_client::IoClient, provider::Factory};
use forge_work::canonical::sha256_hex;
use forge_work::event_delivery::consumer::TaskDeliveryOutcome;
use forge_work::event_delivery::delivery_advice::Advice;
use forge_work::event_delivery::{
    DeliveryEvent, DeliveryKind, RELEASE_STREAM, TASK_STREAM, WORKSPACE_STREAM,
};
use forge_work::publication::publication::PublicationClaimPort;
use forge_work::worker::review_ports::ReviewStorePort;
use forge_work::worker::workspace_sync::{
    Acquire, Assignment, SyncScope, SyncStoreRequest, SyncStoreResponse,
};
use serde_json::{json, Value};
use std::collections::{BTreeMap, VecDeque};
use std::time::Duration;
use uuid::Uuid;

/// Scripted behavior for the `FORGE_TASKS.<profile>` worker consumer test double.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TaskDirective {
    /// Pull from broker, claim in Postgres (`claim_dispatch`), ACK broker, renew lease,
    /// record progress/checkpoint, publish `awaiting_review`, reconcile, and optionally
    /// queue independent review.
    ClaimAndComplete {
        result_text: String,
        workspace_digest: String,
        queue_review: bool,
    },
    /// Pull and claim via `claim_dispatch`, ACK broker, and leave the attempt running
    /// so an external operator cancel can fire mid-flight.
    ClaimOnly,
    /// Pull a duplicate or post-claim notification and verify `WorkerDelivery` settles
    /// `TaskDeliveryOutcome::Resolved` with broker ACK and zero new DB attempts.
    ExpectResolved,
    /// Pull raw notification, emit `+WPI` (`Advice::InProgress`), then `-NAK` (`RetryAfter`).
    SendInProgressThenNak { retry_after: Duration },
    /// Pull raw notification and emit delayed `-NAK` (`RetryAfter`) to drive `max_deliver`
    /// exhaustion and trigger `$JS.EVENT.ADVISORY.CONSUMER.MAX_DELIVERIES`.
    NakForPoisonExhaustion { retry_after: Duration },
}

/// Scripted behavior for the independent review consumer test double.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReviewDirective {
    ReportFindings {
        base_revision: String,
        candidate_commit: String,
        workspace_digest: String,
        findings: Vec<Value>,
    },
    ApproveClean {
        base_revision: String,
        candidate_commit: String,
        workspace_digest: String,
    },
    ReportHandoff {
        base_revision: String,
        candidate_commit: String,
        workspace_digest: String,
        summary: String,
    },
}

/// Scripted behavior for `FORGE_WORKSPACES.<agent>` and `FORGE_RELEASES.<role>` doubles.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BroadcastDirective {
    /// Decode `DeliveryEvent`, record in transcript, and ACK immediately.
    ObserveAndAck,
    /// On `WorkspaceWake`, acquire a real `PgWorkspaceStore` feature turn in Postgres,
    /// assert `main_revision == expected_revision`, release lease, and ACK broker.
    AcquireWorkspaceTargetAndAck { expected_revision: String },
    /// Emit delayed `-NAK` on delivery 1, then ACK on redelivery `>= 2`.
    NakOnceThenAck { retry_after: Duration },
}

/// Observed disposition recorded in `ConsumerDoubleHarness::transcript`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TranscriptDisposition {
    ClaimedAndPublished {
        attempt_id: Uuid,
        reconciliation_receipt_id: Uuid,
        review_id: Option<Uuid>,
    },
    ClaimedRunning {
        attempt_id: Uuid,
    },
    ResolvedNoOp,
    InProgressThenNaked,
    Naked,
    ReviewFinished {
        review_id: Uuid,
        open_findings: usize,
    },
    BroadcastAcked,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConsumerTranscriptEntry {
    pub consumer_group: String,
    pub consumer_name: String,
    pub subject: String,
    pub event_id: Option<Uuid>,
    pub delivery_count: i64,
    pub disposition: TranscriptDisposition,
}

/// Receipt returned after stepping a `TaskConsumerDouble`.
#[derive(Clone, Debug)]
pub struct TaskStepReceipt {
    pub claim: Option<Claim>,
    pub reconciliation_receipt_id: Option<Uuid>,
    pub review_id: Option<Uuid>,
    pub disposition: TranscriptDisposition,
}

/// Receipt returned after stepping a `ReviewConsumerDouble`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReviewStepReceipt {
    pub review_id: Uuid,
    pub task_id: Uuid,
    pub status: String,
}

pub(crate) fn stopped_proof(claim: &Claim) -> StopProof {
    StopProof {
        unit_name: claim.unit_name.clone(),
        scope_stopped: true,
        source: "systemd".into(),
        checked_at: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Micros, true),
    }
}

pub(crate) fn execute_claimed_worker_turn(
    target: &RcSmokeTarget,
    claim: &Claim,
    result_text: &str,
    workspace_digest: &str,
    queue_review: bool,
) -> Result<(Uuid, Option<Uuid>), String> {
    let mut worker = WorkerApi::new(
        PgSession::connect(target.role_config("forge_coding_worker")).map_err(|e| e.to_string())?,
    );
    let mut reconciler = ReconcilerApi::new(
        PgSession::connect(target.role_config("forge_coding_reconciler"))
            .map_err(|e| e.to_string())?,
    );
    if !worker.renew(claim).map_err(|e| e.to_string())? {
        return Err("worker lease renewal returned false".into());
    }
    // Sequence 1 must be kind `plan`; `report_progress` rejects any other kind.
    worker
        .report_progress(claim, 1, "plan", "ConsumerDoubleHarness executing turn")
        .map_err(|e| e.to_string())?;
    worker
        .checkpoint(claim, "ConsumerDoubleHarness checkpoint recorded")
        .map_err(|e| e.to_string())?;
    worker
        .append_result(claim, 0, result_text)
        .map_err(|e| e.to_string())?;
    let sha = sha256_hex(result_text.as_bytes());
    worker
        .publish(
            claim,
            "awaiting_review",
            Some(&ResultManifest {
                sha256: sha,
                byte_count: result_text.len() as i64,
                chunk_count: 1,
            }),
            Some(json!({
                "input_tokens": "256",
                "output_tokens": "96",
                "cached_input_tokens": "0",
                "total_tokens": "352",
                "source": "grok-headless-end-v1",
                "coverage": "complete",
                "session_provenance": "fresh_session"
            })),
            "ConsumerDoubleHarness published result",
            &stopped_proof(claim),
            None,
        )
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "publish returned None".to_string())?;

    let lease = reconciler
        .pending_reconciliations(64)
        .map_err(|e| e.to_string())?
        .into_iter()
        .find(|l| l.attempt_id == claim.attempt_id)
        .ok_or_else(|| "missing pending reconciliation lease".to_string())?;
    let receipt_raw = reconciler
        .reconcile(&lease, workspace_digest, &stopped_proof(claim))
        .map_err(|e| e.to_string())?;
    let receipt_id = Uuid::parse_str(&receipt_raw).map_err(|e| e.to_string())?;

    let review_id = if queue_review {
        worker
            .queue_review(claim, receipt_id)
            .map_err(|e| e.to_string())?
            .map(|s| Uuid::parse_str(&s).map_err(|e| e.to_string()))
            .transpose()?
    } else {
        None
    };
    Ok((receipt_id, review_id))
}

pub(crate) fn settle_cancelled_claim(target: &RcSmokeTarget, claim: &Claim) -> Result<(), String> {
    let mut worker = WorkerApi::new(
        PgSession::connect(target.role_config("forge_coding_worker")).map_err(|e| e.to_string())?,
    );
    let mut reconciler = ReconcilerApi::new(
        PgSession::connect(target.role_config("forge_coding_reconciler"))
            .map_err(|e| e.to_string())?,
    );
    if !worker
        .cancellation_requested(claim)
        .map_err(|e| e.to_string())?
    {
        return Err("expected cancellation_requested == true on active claim".into());
    }
    worker
        .record_stop(
            claim,
            &stopped_proof(claim),
            "ConsumerDoubleHarness observed operator cancel",
            "interrupted",
        )
        .map_err(|e| e.to_string())?;
    let lease = reconciler
        .pending_reconciliations(64)
        .map_err(|e| e.to_string())?
        .into_iter()
        .find(|l| l.attempt_id == claim.attempt_id)
        .ok_or_else(|| "missing reconciliation lease for cancelled attempt".to_string())?;
    reconciler
        .reconcile(&lease, &"9".repeat(64), &stopped_proof(claim))
        .map(|_| ())
        .map_err(|e| e.to_string())
}

pub(crate) fn execute_review_directive(
    target: &RcSmokeTarget,
    worker_id: &str,
    directive: ReviewDirective,
) -> Result<Option<(ReviewStepReceipt, Vec<Value>)>, String> {
    let reconciler_pg = target.role_config("forge_coding_reconciler");
    let pub_store = PgPublicationStore::new(reconciler_pg.clone());
    let rev_store = PgReviewStore::new(DatabaseSessionFactory::new(reconciler_pg));
    let Some(job) = pub_store
        .review_claim(worker_id)
        .map_err(|e| format!("review_claim: {e:?}"))?
    else {
        return Ok(None);
    };
    let review_id = job["review_id"]
        .as_str()
        .and_then(|s| Uuid::parse_str(s).ok())
        .ok_or_else(|| format!("missing review_id in {job}"))?;
    let task_id = job["task_id"]
        .as_str()
        .and_then(|s| Uuid::parse_str(s).ok())
        .ok_or_else(|| format!("missing task_id in {job}"))?;
    if !rev_store
        .review_renew(&job)
        .map_err(|e| format!("review_renew: {}", e.message))?
    {
        return Err("review_renew returned false".into());
    }

    let (disposition, base_rev, candidate, ws_digest, findings, summary) = match directive {
        ReviewDirective::ReportFindings {
            base_revision,
            candidate_commit,
            workspace_digest,
            findings,
        } => (
            "awaiting_review",
            base_revision,
            candidate_commit,
            workspace_digest,
            findings,
            "ConsumerDoubleHarness review execution".to_string(),
        ),
        ReviewDirective::ApproveClean {
            base_revision,
            candidate_commit,
            workspace_digest,
        } => (
            "awaiting_review",
            base_revision,
            candidate_commit,
            workspace_digest,
            Vec::new(),
            "ConsumerDoubleHarness clean approval".to_string(),
        ),
        ReviewDirective::ReportHandoff {
            base_revision,
            candidate_commit,
            workspace_digest,
            summary,
        } => (
            "handoff",
            base_revision,
            candidate_commit,
            workspace_digest,
            Vec::new(),
            summary,
        ),
    };
    let checks_passed = disposition != "handoff";
    let receipt = rev_store
        .review_finish(
            &job,
            &json!({
                "disposition": disposition,
                "candidate_commit": candidate,
                "gate_manifest_sha256": "e".repeat(64),
                "findings": findings,
                "verification": {
                    "checks_passed": checks_passed,
                    "cleanup_confirmed": true,
                    "integration_base": base_rev,
                    "candidate_workspace_digest": ws_digest,
                    "toolchain": "rust-1.97.1",
                    "checks": [{
                        "check_id": "rc-consumer-double",
                        "status": if checks_passed { "passed" } else { "failed" },
                        "head_sha": candidate
                    }]
                },
                "summary": summary
            }),
        )
        .map_err(|e| format!("review_finish: {}", e.message))?;
    let status = receipt["status"].as_str().unwrap_or_default().to_string();
    Ok(Some((
        ReviewStepReceipt {
            review_id,
            task_id,
            status,
        },
        findings,
    )))
}

pub(crate) fn verify_workspace_target_in_db(
    target: &RcSmokeTarget,
    agent: &str,
    expected_revision: &str,
) -> Result<(), String> {
    let assignment = Assignment {
        scope: SyncScope {
            owner: target.owner.clone(),
            project: "homelab".into(),
            agent: agent.to_string(),
        },
        namespace: "cicd".into(),
        claim: format!("forge-{agent}-proxy-smoke-workspace"),
        branch: format!("feature/{agent}"),
    };
    // `workspace_sync_namespace_claim_key` is UNIQUE (namespace, claim). The
    // claim name is the cluster volume identity, so a previous smoke owner
    // still holding it blocks this owner's enroll. Release only that claim.
    let mut admin =
        PgSession::connect(target.role_config("postgres")).map_err(|e| e.to_string())?;
    admin
        .execute_count(
            "DELETE FROM forge_agent.workspace_sync \
              WHERE namespace = $1 AND claim = $2 AND owner_id <> $3",
            &[&assignment.namespace, &assignment.claim, &target.owner],
        )
        .map_err(|e| e.to_string())?;
    let group = register_workspace_store(
        target.role_config("forge_agent"),
        assignment.clone(),
        Uuid::new_v4(),
    )
    .map_err(|e| e.to_string())?;
    let store = Registry::new()
        .register(group)
        .map_err(|e| e.to_string())?
        .freeze()
        .map_err(|e| e.to_string())?
        .into_factories()
        .1
        .create()
        .map_err(|e| e.to_string())?;
    // A pending merge target is observed by the sync lease. Feature writes stay
    // closed until that target is synced (`desired != synced`).
    let observed = store
        .execute(SyncStoreRequest::Acquire(assignment.scope))
        .map_err(|e| e.to_string())?;
    match observed {
        SyncStoreResponse::Acquired(Acquire::Granted(attempt)) => {
            if attempt.main_revision != expected_revision {
                return Err(format!(
                    "workspace `{agent}` observed main_revision `{}` != `{expected_revision}`",
                    attempt.main_revision
                ));
            }
            Ok(())
        }
        other => Err(format!("unexpected workspace acquire response: {other:?}")),
    }
}

/// Transport-neutral consumer test-double harness backed by `MemoryBrokerDouble`.
pub struct ConsumerDoubleHarness {
    target: Option<RcSmokeTarget>,
    broker: MemoryBrokerDouble,
    worker_id: String,
    incarnation: Uuid,
    kernel_assertions: bool,
    task_scripts: BTreeMap<String, VecDeque<TaskDirective>>,
    review_scripts: VecDeque<ReviewDirective>,
    broadcast_scripts: BTreeMap<(String, String), VecDeque<BroadcastDirective>>,
    transcript: Vec<ConsumerTranscriptEntry>,
}

impl ConsumerDoubleHarness {
    pub fn with_memory_broker(
        target: Option<RcSmokeTarget>,
        broker: MemoryBrokerDouble,
        worker_id: impl Into<String>,
        incarnation: Uuid,
    ) -> Self {
        Self {
            target,
            broker,
            worker_id: worker_id.into(),
            incarnation,
            kernel_assertions: false,
            task_scripts: BTreeMap::new(),
            review_scripts: VecDeque::new(),
            broadcast_scripts: BTreeMap::new(),
            transcript: Vec::new(),
        }
    }

    /// Enable automatic Slice 2B `PgKernelStore` state-machine assertions after each consumer step.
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

    pub fn step_task(&mut self, profile: &str) -> Result<Option<TaskStepReceipt>, String> {
        let directive = self
            .task_scripts
            .get_mut(profile)
            .and_then(VecDeque::pop_front)
            .ok_or_else(|| format!("no scripted TaskDirective queued for `{profile}`"))?;

        match directive {
            TaskDirective::SendInProgressThenNak { retry_after } => {
                let Some(msg) = self
                    .broker
                    .pull(profile, Duration::from_millis(100))
                    .map_err(|e| e.to_string())?
                else {
                    return Ok(None);
                };
                let event = DeliveryEvent::from_payload(msg.payload()).ok();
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
                    event_id: event.map(|e| e.event_id),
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
                let Some(msg) = self
                    .broker
                    .pull(profile, Duration::from_millis(100))
                    .map_err(|e| e.to_string())?
                else {
                    return Ok(None);
                };
                let event = DeliveryEvent::from_payload(msg.payload()).ok();
                let count = msg.delivery_count().map_err(|e| e.to_string())?;
                msg.execute(DeliveryReply::Advise(Advice::RetryAfter(retry_after)))
                    .map_err(|e| e.to_string())?;
                let disp = TranscriptDisposition::Naked;
                self.transcript.push(ConsumerTranscriptEntry {
                    consumer_group: TASK_STREAM.into(),
                    consumer_name: profile.to_string(),
                    subject: msg.subject().to_string(),
                    event_id: event.map(|e| e.event_id),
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
                let target = self
                    .target
                    .as_ref()
                    .ok_or_else(|| "DB-backed TaskDirective requires RcSmokeTarget".to_string())?
                    .clone();
                let pre_fp =
                    if self.kernel_assertions && matches!(other, TaskDirective::ExpectResolved) {
                        Some(rc_kernel_verifier::tenant_kernel_fingerprint(&target)?)
                    } else {
                        None
                    };
                let sessions =
                    DatabaseSessionFactory::new(target.role_config("forge_coding_worker"));
                let mut delivery =
                    WorkerDelivery::with_transport(Box::new(self.broker.clone()), sessions);
                let profiles = vec![profile.to_string()];
                let Some(outcome) = delivery
                    .consume_next(&self.worker_id, &self.incarnation.to_string(), &profiles)
                    .map_err(|e| e.to_string())?
                else {
                    return Ok(None);
                };
                self.finish_db_task_directive(&target, profile, other, outcome, pre_fp)
            }
        }
    }

    fn finish_db_task_directive(
        &mut self,
        target: &RcSmokeTarget,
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
                    let after = rc_kernel_verifier::tenant_kernel_fingerprint(target)?;
                    if before != after {
                        return Err(format!(
                            "ExpectResolved mutated kernel state: {before:?} -> {after:?}"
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
                    rc_kernel_verifier::assert_claimed_lease(target, &claim)?;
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
                    rc_kernel_verifier::assert_claimed_lease(target, &claim)?;
                }
                let (receipt_id, review_id) = execute_claimed_worker_turn(
                    target,
                    &claim,
                    &result_text,
                    &workspace_digest,
                    queue_review,
                )?;
                if self.kernel_assertions {
                    rc_kernel_verifier::assert_worker_published(target, &claim, review_id)?;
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
                "unexpected TaskDeliveryOutcome for directive: {other:?}"
            )),
        }
    }

    pub fn settle_cancelled(&self, claim: &Claim) -> Result<(), String> {
        let target = self
            .target
            .as_ref()
            .ok_or_else(|| "settle_cancelled requires RcSmokeTarget".to_string())?;
        settle_cancelled_claim(target, claim)?;
        if self.kernel_assertions {
            rc_kernel_verifier::assert_cancelled_settled(target, claim)?;
        }
        Ok(())
    }

    pub fn step_review(&mut self) -> Result<Option<ReviewStepReceipt>, String> {
        let target = self
            .target
            .as_ref()
            .ok_or_else(|| "step_review requires RcSmokeTarget".to_string())?
            .clone();
        let directive = self
            .review_scripts
            .pop_front()
            .ok_or_else(|| "no scripted ReviewDirective queued".to_string())?;
        let Some((receipt, expected_findings)) =
            execute_review_directive(&target, "rc-double-reviewer", directive)?
        else {
            return Ok(None);
        };
        if self.kernel_assertions {
            rc_kernel_verifier::assert_review_finished(&target, &receipt, &expected_findings)?;
        }
        let open_findings = expected_findings.len();
        self.transcript.push(ConsumerTranscriptEntry {
            consumer_group: "FORGE_REVIEWS".into(),
            consumer_name: "rc-double-reviewer".into(),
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
        let target = self
            .target
            .as_ref()
            .ok_or_else(|| "claim_publication requires RcSmokeTarget".to_string())?;
        PgPublicationStore::new(target.role_config("forge_coding_reconciler"))
            .publication_claim("rc-double-publisher")
            .map_err(|e| format!("publication_claim: {e:?}"))
    }

    pub fn step_workspace(&mut self, agent: &str) -> Result<Option<DeliveryEvent>, String> {
        self.step_broadcast(WORKSPACE_STREAM, agent)
    }

    pub fn step_release(&mut self, role: &str) -> Result<Option<DeliveryEvent>, String> {
        self.step_broadcast(RELEASE_STREAM, role)
    }

    fn step_broadcast(
        &mut self,
        stream: &str,
        consumer: &str,
    ) -> Result<Option<DeliveryEvent>, String> {
        let key = (stream.to_string(), consumer.to_string());
        let directive = self
            .broadcast_scripts
            .get(&key)
            .and_then(|q| q.front())
            .cloned()
            .unwrap_or(BroadcastDirective::ObserveAndAck);
        let Some((subject, payload, deliveries, seq)) =
            self.broker.pull_broadcast(stream, consumer)
        else {
            return Ok(None);
        };
        let event = DeliveryEvent::from_payload(&payload).map_err(|e| e.to_string())?;

        match directive {
            BroadcastDirective::NakOnceThenAck { .. } if deliveries == 1 => {
                self.broker.settle_broadcast(stream, consumer, seq, false);
                self.transcript.push(ConsumerTranscriptEntry {
                    consumer_group: stream.to_string(),
                    consumer_name: consumer.to_string(),
                    subject,
                    event_id: Some(event.event_id),
                    delivery_count: deliveries,
                    disposition: TranscriptDisposition::Naked,
                });
                return Ok(Some(event));
            }
            BroadcastDirective::AcquireWorkspaceTargetAndAck { expected_revision } => {
                let target = self
                    .target
                    .as_ref()
                    .ok_or_else(|| "workspace DB turn requires RcSmokeTarget".to_string())?;
                if !matches!(event.kind, DeliveryKind::WorkspaceWake { .. }) {
                    return Err("expected WorkspaceWake payload".into());
                }
                verify_workspace_target_in_db(target, consumer, &expected_revision)?;
            }
            BroadcastDirective::ObserveAndAck | BroadcastDirective::NakOnceThenAck { .. } => {}
        }

        if let Some(q) = self.broadcast_scripts.get_mut(&key) {
            let _ = q.pop_front();
        }
        self.broker.settle_broadcast(stream, consumer, seq, true);
        self.transcript.push(ConsumerTranscriptEntry {
            consumer_group: stream.to_string(),
            consumer_name: consumer.to_string(),
            subject,
            event_id: Some(event.event_id),
            delivery_count: deliveries,
            disposition: TranscriptDisposition::BroadcastAcked,
        });
        Ok(Some(event))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::boot::delivery_advisory::AdvisoryPull;
    use crate::io_client::task_notification::TaskPull;
    use forge_work::event_delivery::DELIVERY_SCHEMA_VERSION;

    #[test]
    fn rc_target_and_memory_consumer_harness_operate_offline_with_dedup_nak_and_advisories() {
        assert_eq!(RcSmokeTarget::from_map(&BTreeMap::new()), Ok(None));
        assert!(
            RcSmokeTarget::from_map(&BTreeMap::from([("FORGE_RC_SMOKE".into(), "1".into())]))
                .is_err()
        );
        assert!(RcSmokeTarget::from_map(&BTreeMap::from([
            ("FORGE_RC_SMOKE".into(), "1".into()),
            ("FORGE_RC_PG_HOST".into(), "127.0.0.1".into()),
        ]))
        .is_err());

        let broker = MemoryBrokerDouble::new(
            2,
            vec!["codex".into(), "grok".into()],
            vec!["portal".into(), "pg-proxy".into()],
        );
        let mut harness =
            ConsumerDoubleHarness::with_memory_broker(None, broker.clone(), "w-1", Uuid::new_v4())
                .with_kernel_assertions(true);

        let ev_id = Uuid::new_v4();
        let task_id = Uuid::new_v4();
        let dispatch = DeliveryEvent {
            schema_version: DELIVERY_SCHEMA_VERSION,
            event_id: ev_id,
            kind: DeliveryKind::TaskDispatch {
                task_id,
                profile: "grok-primary".into(),
            },
        };
        let r1 = broker.execute(dispatch.clone()).unwrap();
        let r2 = broker.execute(dispatch).unwrap();
        assert_eq!(r1.sequence, r2.sequence, "Nats-Msg-Id dedup must hold");

        harness.script_task(
            "grok-primary",
            TaskDirective::SendInProgressThenNak {
                retry_after: Duration::from_millis(20),
            },
        );
        harness.script_task(
            "grok-primary",
            TaskDirective::NakForPoisonExhaustion {
                retry_after: Duration::from_millis(20),
            },
        );
        assert!(harness.step_task("grok-primary").unwrap().is_some());
        assert!(harness.step_task("grok-primary").unwrap().is_some());
        assert!(
            TaskPull::pull(&broker, "grok-primary", Duration::from_millis(10))
                .unwrap()
                .is_none(),
            "poison task must stop redelivering after max_deliver == 2"
        );
        let adv = AdvisoryPull::pull(&broker, Duration::from_millis(10))
            .unwrap()
            .expect("max_deliver advisory emitted");
        assert_eq!(
            adv.original_event("grok-primary", r1.sequence).unwrap(),
            Some(ev_id.to_string())
        );
        adv.acknowledge().unwrap();

        let rel_ev = DeliveryEvent {
            schema_version: DELIVERY_SCHEMA_VERSION,
            event_id: Uuid::new_v4(),
            kind: DeliveryKind::ReleaseReady {
                version: "rc-20261210".into(),
                roles: vec!["portal".into(), "pg-proxy".into()],
            },
        };
        broker.execute(rel_ev.clone()).unwrap();
        harness.script_release(
            "portal",
            BroadcastDirective::NakOnceThenAck {
                retry_after: Duration::from_millis(25),
            },
        );
        assert_eq!(
            harness.step_release("portal").unwrap(),
            Some(rel_ev.clone())
        );
        assert_eq!(
            harness.step_release("portal").unwrap(),
            Some(rel_ev.clone())
        );
        assert_eq!(harness.step_release("portal").unwrap(), None);
        assert_eq!(harness.step_release("pg-proxy").unwrap(), Some(rel_ev));
        assert_eq!(harness.transcript().len(), 5);
    }
}
