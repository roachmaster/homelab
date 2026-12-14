//! Submit a single durable Job intent and observe controller-owned evidence.
use crate::io_client::{execute_transaction, TransactionClient, TransactionMode};
use crate::AdapterError;
use forge_core::io_client::IoClient;
use forge_work::worker::workspace_sync::WorkspaceJobResult;
use forge_work::worker::workspace_sync::{
    Assignment, JobError, JobOutcome, PublishGrant, PublishLease, PublishOrderObservation,
    RepairLease, RepairObservation, RepairStop, SyncAttempt, WriterIntent, WriterMessage,
};
use serde_json::{json, Value};
use std::sync::Arc;
use uuid::Uuid;

const ADMIT: &str = "SELECT forge_agent.admit_workspace_job($1,$2,$3,$4,$5,$6,$7)";

/// Retrieve an admitted order whose assignment still holds its writer lease.
pub(super) fn active_claim_order(
    tx: &mut crate::tx::Tx<'_, '_>,
    owner: &str,
    project: &str,
) -> Result<Option<WriterIntent>, AdapterError> {
    let rows = tx.query_rows(
        "SELECT order_lease, intent FROM forge_kernel.active_workspace_claim_orders($1,$2)",
        &[&owner, &project],
    )?;
    match rows.as_slice() {
        [] => Ok(None),
        [row] => {
            let lease: Uuid = row.try_get("order_lease")?;
            let raw: Value = row.try_get("intent")?;
            let intent: WriterIntent = serde_json::from_value(raw)
                .map_err(|err| AdapterError::Protocol(format!("invalid workspace order: {err}")))?;
            if intent.lease != lease
                || intent.assignment.scope.owner != owner
                || intent.assignment.scope.project != project
            {
                return Err(AdapterError::Protocol(
                    "workspace order identity mismatch".into(),
                ));
            }
            Ok(Some(intent))
        }
        _ => Err(AdapterError::OutcomeConflict(format!(
            "multiple active workspace orders for assignment {owner}/{project}"
        ))),
    }
}

#[derive(Clone)]
pub(crate) struct WorkspaceOrders {
    transactions: Arc<dyn TransactionClient>,
    assignment: Assignment,
    holder: Uuid,
}
#[derive(Clone)]
pub(crate) struct SyncOrders(pub(crate) WorkspaceOrders);
#[derive(Clone)]
pub(crate) struct RepairOrders(pub(crate) WorkspaceOrders);
#[derive(Clone)]
pub struct PublishOrders(pub(crate) WorkspaceOrders);

impl WorkspaceOrders {
    pub(crate) fn new(
        transactions: Arc<dyn TransactionClient>,
        assignment: Assignment,
        holder: Uuid,
    ) -> Self {
        Self {
            transactions,
            assignment,
            holder,
        }
    }
    fn observe(
        &self,
        kind: &str,
        lease: Uuid,
        main: &str,
        repair: Value,
    ) -> Result<Option<WorkspaceJobResult>, String> {
        let scope = &self.assignment.scope;
        let expected = json!({"assignment":self.assignment,"kind":kind,"main":main,"lease":lease,"repair":repair});
        execute_transaction(self.transactions.as_ref(), TransactionMode::Default, |tx| {
            let row = tx
                .call_json(
                    ADMIT,
                    &[
                        &scope.owner,
                        &scope.project,
                        &scope.agent,
                        &self.holder,
                        &lease,
                        &kind,
                        &main,
                    ],
                )?
                .ok_or_else(|| bad("missing admission result"))?;
            if row.get("intent") != Some(&expected) {
                return Err(bad("workspace Job intent mismatch"));
            }
            let result = row
                .get("result")
                .ok_or_else(|| bad("missing controller observation"))?;
            if result.is_null() {
                return Ok(None);
            }
            let uid = |field: &str| {
                row[field]
                    .as_str()
                    .and_then(|v| v.parse::<Uuid>().ok())
                    .ok_or_else(|| bad("missing bound Kubernetes UID"))
            };
            let outcome = serde_json::from_value(result["outcome"].clone())
                .map_err(|_| bad("invalid workspace Job result"))?;
            if outcome == WorkspaceJobResult::OomKilled {
                return if forge_work::worker::workspace_sync::writer_oom_stopped(
                    &result["pod"],
                    &self.assignment.namespace,
                    uid("job_uid")?,
                    uid("pod_uid")?,
                ) {
                    Ok(Some(outcome))
                } else {
                    Err(bad("OOM result lacks exact terminal writer evidence"))
                };
            }
            let message = WriterMessage::from_pod(
                &result["pod"],
                &self.assignment.namespace,
                uid("job_uid")?,
                uid("pod_uid")?,
                &outcome,
            )
            .map_err(bad)?;
            if matches!(
                result["outcome"]["status"].as_str(),
                Some("published" | "aborted")
            ) && result["pod"]["status"]["phase"] != "Succeeded"
            {
                return Err(bad("failed Pod cannot certify a successful result"));
            }
            let checkpoint_lease = if kind == "Repair" {
                repair["task_id"]
                    .as_str()
                    .and_then(|v| v.parse().ok())
                    .ok_or_else(|| bad("missing repair checkpoint identity"))?
            } else {
                lease
            };
            if !message.agrees_with(&outcome, &self.assignment, checkpoint_lease, main) {
                return Err(bad(
                    "workspace outcome differs from the bound writer's termination receipt",
                ));
            }
            Ok(Some(outcome))
        })
        .map_err(|e| e.to_string())
    }
}

fn bad(message: &str) -> AdapterError {
    AdapterError::Protocol(message.into())
}
fn revision(s: &str) -> bool {
    s.len() == 40
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

impl IoClient for SyncOrders {
    type Request = SyncAttempt;
    type Response = JobOutcome;
    type Error = JobError;
    fn execute(&self, a: SyncAttempt) -> Result<JobOutcome, JobError> {
        if a.scope != self.0.assignment.scope || a.lease.is_nil() || !revision(&a.main_revision) {
            return Err(JobError::Uncertain("invalid sync order identity".into()));
        }
        match self
            .0
            .observe("Sync", a.lease, &a.main_revision, Value::Null)
            .map_err(JobError::Uncertain)?
        {
            None => Ok(JobOutcome::Pending),
            Some(WorkspaceJobResult::OomKilled) => Err(JobError::WriterOom),
            Some(WorkspaceJobResult::RemoteChanged { observed }) => {
                Err(JobError::MainChanged(observed))
            }
            Some(WorkspaceJobResult::Published {
                main_revision,
                feature_revision,
            }) if main_revision == a.main_revision && revision(&feature_revision) => {
                Ok(JobOutcome::Synced { main_revision })
            }
            Some(WorkspaceJobResult::Conflict { conflict }) => Err(JobError::Conflict(conflict)),
            Some(WorkspaceJobResult::Retry { reason })
                if !reason.is_empty() && reason.len() <= 2048 =>
            {
                Err(JobError::Retryable(reason))
            }
            _ => Err(JobError::Uncertain("unbound sync completion".into())),
        }
    }
}

impl IoClient for RepairOrders {
    type Request = RepairLease;
    type Response = RepairObservation;
    type Error = String;
    fn execute(&self, a: RepairLease) -> Result<RepairObservation, String> {
        if a.assignment != self.0.assignment || a.lease.is_nil() || a.repair.task_id.is_nil() {
            return Err("invalid repair order identity".into());
        }
        let main = &a.repair.conflict.main_revision;
        match self.0.observe("Repair", a.lease, main, json!(a.repair))? {
            None => Ok(RepairObservation::Pending),
            Some(WorkspaceJobResult::OomKilled) if a.repair.stage.job_action() == Some("abort") => {
                Ok(RepairObservation::Stopped {
                    writer_lease: a.lease,
                    task_id: a.repair.task_id,
                    outcome: RepairStop::AbortOom,
                })
            }
            Some(WorkspaceJobResult::OomKilled)
                if a.repair.stage.job_action() == Some("continue") =>
            {
                Ok(RepairObservation::Stopped {
                    writer_lease: a.lease,
                    task_id: a.repair.task_id,
                    outcome: RepairStop::Failure("bound repair writer was OOMKilled".into()),
                })
            }
            Some(WorkspaceJobResult::Conflict { conflict })
                if a.repair.stage.job_action() == Some("continue")
                    && conflict.main_revision == *main
                    && conflict.feature_revision == a.repair.conflict.feature_revision
                    && !conflict.paths.is_empty() =>
            {
                Ok(RepairObservation::Stopped {
                    writer_lease: a.lease,
                    task_id: a.repair.task_id,
                    outcome: RepairStop::Failure(
                        "owner repair stopped on unresolved conflicts".into(),
                    ),
                })
            }
            Some(WorkspaceJobResult::Retry { reason })
                if a.repair.stage.job_action() == Some("continue")
                    && !reason.trim().is_empty()
                    && reason.len() <= 2048 =>
            {
                Ok(RepairObservation::Stopped {
                    writer_lease: a.lease,
                    task_id: a.repair.task_id,
                    outcome: RepairStop::Failure(reason),
                })
            }
            Some(WorkspaceJobResult::Aborted { checkpoint })
                if a.repair.stage.job_action() == Some("abort")
                    && checkpoint == a.repair.conflict.feature_revision =>
            {
                Ok(RepairObservation::Stopped {
                    writer_lease: a.lease,
                    task_id: a.repair.task_id,
                    outcome: RepairStop::Restored(checkpoint),
                })
            }
            Some(WorkspaceJobResult::Published {
                main_revision,
                feature_revision,
            }) if main_revision == *main
                && revision(&feature_revision)
                && a.repair.stage.job_action() == Some("continue") =>
            {
                Ok(RepairObservation::Verified {
                    writer_lease: a.lease,
                    task_id: a.repair.task_id,
                    main_revision,
                })
            }
            _ => Err("workspace repair has no verified publication".into()),
        }
    }
}

impl PublishOrders {
    pub fn admit_or_observe(
        &self,
        lease: &PublishLease,
    ) -> Result<PublishOrderObservation, String> {
        if lease.assignment != self.0.assignment
            || lease.lease.is_nil()
            || lease.verification_receipt_id.is_nil()
            || !revision(&lease.main_revision)
        {
            return Err("invalid publish order identity".into());
        }
        let scope = &self.0.assignment.scope;
        execute_transaction(
            self.0.transactions.as_ref(),
            TransactionMode::Default,
            |tx| {
                let row = tx
                    .call_json(
                        ADMIT,
                        &[
                            &scope.owner,
                            &scope.project,
                            &scope.agent,
                            &self.0.holder,
                            &lease.lease,
                            &"Publish",
                            &lease.main_revision,
                        ],
                    )?
                    .ok_or_else(|| bad("missing publish admission result"))?;
                let intent = row
                    .get("intent")
                    .ok_or_else(|| bad("missing admitted publish intent"))?;
                if intent["kind"] != "Publish"
                    || intent["lease"] != lease.lease.to_string()
                    || intent["main"] != lease.main_revision
                    || intent["assignment"] != json!(self.0.assignment)
                {
                    return Err(bad("admitted publish intent differs from lease"));
                }
                let grant: PublishGrant = serde_json::from_value(intent["publish"].clone())
                    .map_err(|_| bad("missing publish grant in admitted order"))?;
                grant
                    .validate_for(&self.0.assignment, &lease.main_revision)
                    .map_err(|e| AdapterError::Protocol(e))?;
                if grant.receipt_id != lease.verification_receipt_id {
                    return Err(bad("admitted publish receipt id differs from lease"));
                }
                let result = row
                    .get("result")
                    .ok_or_else(|| bad("missing controller observation"))?;
                if result.is_null() {
                    return Ok(PublishOrderObservation::Pending { grant });
                }
                let uid = |field: &str| {
                    row[field]
                        .as_str()
                        .and_then(|v| v.parse::<Uuid>().ok())
                        .ok_or_else(|| bad("missing bound Kubernetes UID"))
                };
                let status = result["outcome"]["status"]
                    .as_str()
                    .ok_or_else(|| bad("missing publish outcome status"))?;
                match status {
                    "published" => {
                        let job_uid = uid("job_uid")?;
                        let pod_uid = uid("pod_uid")?;
                        if !forge_work::worker::workspace_sync::pod_stopped(
                            &result["pod"],
                            &self.0.assignment.namespace,
                            job_uid,
                            pod_uid,
                        ) || result["pod"]["status"]["phase"] != "Succeeded"
                        {
                            return Err(bad("published result lacks exact stopped Pod evidence"));
                        }
                        let msg: WriterMessage = serde_json::from_value(result["outcome"].clone())
                            .map_err(|_| bad("invalid published outcome"))?;
                        let writer_terminated = result["pod"]["status"]["containerStatuses"]
                            .as_array()
                            .and_then(|list| list.iter().find(|c| c["name"] == "writer"))
                            .map(|c| &c["state"]["terminated"])
                            .ok_or_else(|| bad("missing terminated writer container"))?;
                        if writer_terminated["exitCode"].as_i64() != Some(0) {
                            return Err(bad("published writer container did not exit 0"));
                        }
                        let raw_msg = writer_terminated["message"]
                            .as_str()
                            .ok_or_else(|| bad("missing writer termination message"))?;
                        let term_msg: WriterMessage = serde_json::from_str(raw_msg)
                            .map_err(|_| bad("invalid writer termination message"))?;
                        if term_msg != msg {
                            return Err(bad(
                                "published outcome differs from bound writer termination receipt",
                            ));
                        }
                        let WriterMessage::Published {
                            ref_name,
                            before_oid,
                            after_oid,
                            tree_sha,
                            verification_digest,
                        } = msg
                        else {
                            return Err(bad("unexpected publish outcome variant"));
                        };
                        if ref_name != grant.target_ref
                            || verification_digest != grant.verification_digest
                            || !revision(&before_oid)
                            || !revision(&after_oid)
                            || !revision(&tree_sha)
                        {
                            return Err(bad("published outcome disagrees with admitted grant"));
                        }
                        Ok(PublishOrderObservation::Published {
                            ref_name,
                            before_oid,
                            after_oid,
                            tree_sha,
                            verification_digest,
                        })
                    }
                    "oom_killed" => {
                        if forge_work::worker::workspace_sync::writer_oom_stopped(
                            &result["pod"],
                            &self.0.assignment.namespace,
                            uid("job_uid")?,
                            uid("pod_uid")?,
                        ) {
                            Ok(PublishOrderObservation::OomKilled)
                        } else {
                            Err(bad("OOM result lacks exact terminal writer evidence"))
                        }
                    }
                    "retry" => {
                        let job_uid = uid("job_uid")?;
                        let pod_uid = uid("pod_uid")?;
                        if !forge_work::worker::workspace_sync::pod_stopped(
                            &result["pod"],
                            &self.0.assignment.namespace,
                            job_uid,
                            pod_uid,
                        ) {
                            return Err(bad("retry result lacks exact stopped Pod evidence"));
                        }
                        let msg: WriterMessage = serde_json::from_value(result["outcome"].clone())
                            .map_err(|_| bad("invalid publish retry outcome"))?;
                        let writer_terminated = result["pod"]["status"]["containerStatuses"]
                            .as_array()
                            .and_then(|list| list.iter().find(|c| c["name"] == "writer"))
                            .map(|c| &c["state"]["terminated"])
                            .ok_or_else(|| bad("missing terminated writer container"))?;
                        if writer_terminated["exitCode"].as_i64() != Some(0) {
                            return Err(bad("retry writer container did not exit 0"));
                        }
                        let raw_msg = writer_terminated["message"]
                            .as_str()
                            .ok_or_else(|| bad("missing writer termination message"))?;
                        let term_msg: WriterMessage = serde_json::from_str(raw_msg)
                            .map_err(|_| bad("invalid writer termination message"))?;
                        if term_msg != msg {
                            return Err(bad(
                                "retry outcome differs from bound writer termination receipt",
                            ));
                        }
                        let WriterMessage::Retry { reason } = msg else {
                            return Err(bad("unexpected publish retry variant"));
                        };
                        if reason.trim().is_empty() || reason.len() > 2048 {
                            return Err(bad("invalid publish retry reason"));
                        }
                        Ok(PublishOrderObservation::Retry { reason })
                    }
                    _ => Err(bad("unsupported publish order disposition")),
                }
            },
        )
        .map_err(|e| e.to_string())
    }
}

impl IoClient for PublishOrders {
    type Request = PublishLease;
    type Response = PublishOrderObservation;
    type Error = String;

    fn execute(&self, request: PublishLease) -> Result<PublishOrderObservation, String> {
        self.admit_or_observe(&request)
    }
}
