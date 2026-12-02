use serde_json::{json, Value};
use uuid::Uuid;

use crate::canonical::{canonical_json, sha256_hex};
use crate::execution_policy::sha256_canonical;
use crate::external_review::{parse_verdict, validate_target};
use crate::external_tx::{ExternalTx, LockMode};
use crate::external_workflow::{opt_uuid, ExternalWorkflowStore};
use crate::model_route::format_iso;
use crate::retry_policy::AGENT_RETRY_LIMIT;
use crate::work_actors::{Actor, ActorKind};
use crate::work_error::WorkError;
use crate::workflow::{int_of, prepare_title, text, uuid_of};
use crate::workflow_ingress::parse_ts;

use super::*;

impl ExternalWorkflowStore {
    /// _insert_task: the coding task row + workflow role +
    /// the first 'queued' event.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn insert_task(
        &self,
        tx: &mut dyn ExternalTx,
        w: &Value,
        task_id: Uuid,
        mode: &str,
        profile: &str,
        recipe: &Value,
        prompt: &str,
        criteria: &str,
        base: &str,
        role: &str,
    ) -> Result<(), WorkError> {
        let intent = json!({
            "workflow_id": uuid_of(w, "workflow_id").to_string(),
            "task_id": task_id.to_string(),
            "mode": mode,
            "profile": profile,
            "recipe_digest": recipe["digest"],
            "prompt": prompt,
            "criteria": criteria,
            "base": base,
        });
        let project = text(w, "project_alias");
        tx.insert_task_row(&json!({
            "owner_id": self.owner,
            "project_alias": project,
            "id": task_id.to_string(),
            "idempotency_key": task_id.to_string(),
            "intent_digest": sha256_canonical(&intent),
            "base_revision": base,
            "mode": mode,
            "agent_profile": profile,
            "title": prepare_title(prompt)?,
            "prompt": prompt,
            "acceptance_criteria": criteria,
            "pinned_recipe": recipe["recipe"],
            "recipe_digest": recipe["digest"],
            "status": "queued",
            "revision": 1,
            "auto_repair": false,
            "review_required": false,
        }))?;
        tx.insert_workflow_task(project, task_id, uuid_of(w, "workflow_id"), role)?;
        tx.insert_event(
            project,
            task_id,
            "queued",
            json!({
                "workflow_id": uuid_of(w, "workflow_id").to_string(),
                "status": "queued",
                "revision": 1,
                "task_id": task_id.to_string(),
                "project_alias": project,
                "recipe_digest": recipe["digest"],
            }),
            &Actor::new(ActorKind::Agent, profile),
            None,
            None,
            true,
        )?;
        tx.notify_jobs()
    }

    /// _queue_review: bind the immutable target, insert the
    /// reviewer task and the review row, advance to the
    /// review phase.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn queue_review(
        &self,
        tx: &mut dyn ExternalTx,
        w: &mut Value,
        task: &Value,
        artifact: &Value,
        kind: &str,
        retry: i64,
        correction: Option<&str>,
    ) -> Result<(), WorkError> {
        let task_id = Uuid::new_v4();
        let review_id = Uuid::new_v4();
        let recipe = w["snapshot"]["recipes"]["reviewer_review"].clone();
        let root = self.task(tx, w, Some(uuid_of(w, "root_task_id")))?;
        let candidate = if kind == "code" && !w["state"]["candidate"].is_null() {
            Some(w["state"]["candidate"].clone())
        } else {
            None
        };
        let review_base_revision = match &candidate {
            Some(candidate) => candidate["candidate_commit"].clone(),
            None => w["state"]["base_revision"].clone(),
        };
        let attestations: Vec<Value> = match &candidate {
            Some(candidate) => candidate["protected_gate_changes"]
                .as_array()
                .map(|changes| {
                    changes
                        .iter()
                        .map(|change| change["finding_id"].clone())
                        .collect()
                })
                .unwrap_or_default(),
            None => Vec::new(),
        };
        let mut target = json!({
            "version": if candidate.is_some()
                && w["state"]["identity_protocol"].as_str() == Some("content-v2") {
                2
            } else {
                1
            },
            "kind": "external_database_review",
            "workflow_id": uuid_of(w, "workflow_id").to_string(),
            "review_id": review_id.to_string(),
            "reviewer_task_id": task_id.to_string(),
            "reviewer_profile": text(w, "reviewer_profile"),
            "target_kind": kind,
            "source_task_id": uuid_of(task, "id").to_string(),
            "source_assignment_id": artifact["assignment_id"],
            "source_sha256": artifact["sha256"],
            "source_revision": task["revision"],
            "source_base_revision": task["base_revision"],
            "review_base_revision": review_base_revision,
            "request_prompt": root["prompt"],
            "acceptance_criteria": root["acceptance_criteria"],
            "source_content": artifact["content"],
            "approved_plan": if kind == "code" {
                w["state"]["approved_plan"].clone()
            } else {
                Value::Null
            },
            "candidate": candidate,
            "required_attestations": attestations,
        });
        crate::defect::merge_defect_context(&mut target, &root);
        let raw = canonical_json(&target);
        let digest = sha256_hex(raw.as_bytes());
        validate_target(&raw, &digest).map_err(WorkError::store)?;
        let mut prompt = format!(
            "Independently review the complete external {kind} artifact supplied in external-review.json. Return only the bound structured verdict; do not edit or publish source."
        );
        if let Some(correction) = correction {
            prompt += &format!(
                " Previous review could not be consumed: {} Correct the JSON contract against the complete unchanged source; do not echo Markdown or manufacture approval.",
                correction.chars().take(1024).collect::<String>()
            );
        }
        self.insert_task(
            tx,
            w,
            task_id,
            "review",
            text(w, "reviewer_profile"),
            &recipe,
            &prompt,
            "Review the full supplied artifact and current source; verify every protected gate change.",
            text(&target, "review_base_revision"),
            "reviewer",
        )?;
        if root["task_kind"].as_str() == Some("defect") {
            tx.update_task_row(
                text(w, "project_alias"),
                task_id,
                &json!({"task_kind": "defect", "defect": root["defect"]}),
            )?;
        }
        tx.insert_review_row(&json!({
            "review_id": review_id.to_string(),
            "workflow_id": uuid_of(w, "workflow_id").to_string(),
            "owner_id": self.owner,
            "project_alias": text(w, "project_alias"),
            "source_task_id": uuid_of(task, "id").to_string(),
            "source_assignment_id": artifact["assignment_id"],
            "source_sha256": artifact["sha256"],
            "target_kind": kind,
            "reviewer_task_id": task_id.to_string(),
            "target_json": raw,
            "target_sha256": digest,
        }))?;
        w["state"]["active_review_id"] = json!(review_id.to_string());
        w["state"]["review_retries"] = json!(retry);
        self.save(
            tx,
            w,
            &format!(
                "Independent Codex {kind} review queued with the complete immutable artifact."
            ),
            Some(if kind == "plan" {
                "plan_review"
            } else {
                "code_review"
            }),
            Some(task_id),
            None,
        )
    }

    /// _native_artifact: the reviewer's published result,
    /// chunk-verified against its reconciliation receipt.
    pub(crate) fn native_artifact(
        &self,
        tx: &mut dyn ExternalTx,
        w: &Value,
        task: &Value,
        accepted_revision: Option<i64>,
    ) -> Result<Option<Value>, WorkError> {
        let revision = match accepted_revision {
            None => {
                if text(task, "status") != "awaiting_review" {
                    return Ok(None);
                }
                int_of(task, "revision")
            }
            Some(accepted) => {
                if text(task, "status") != "completed" || int_of(task, "revision") != accepted + 1 {
                    return Ok(None);
                }
                accepted
            }
        };
        let Some(attempt_id) = opt_uuid(task, "latest_attempt_id") else {
            return Ok(None);
        };
        let Some(a) = tx.native_attempt(
            text(w, "project_alias"),
            uuid_of(task, "id"),
            attempt_id,
            revision,
        )?
        else {
            return Ok(None);
        };
        let byte_count = a["result_byte_count"].as_i64().unwrap_or(0);
        if byte_count == 0 || byte_count > crate::external_workflow::MAX_NATIVE_VERDICT as i64 {
            return Err(WorkError::store("Native reviewer verdict exceeds contract"));
        }
        let chunks = tx.result_chunks(
            text(w, "project_alias"),
            uuid_of(task, "id"),
            uuid_of(&a, "attempt_id"),
        )?;
        let content: String = chunks.concat();
        if chunks.len() as i64 != a["result_chunk_count"].as_i64().unwrap_or(-1)
            || content.len() as i64 != byte_count
            || sha256_hex(content.as_bytes()) != text(&a, "result_sha256")
        {
            return Err(WorkError::store(
                "Native reviewer result does not match its receipt",
            ));
        }
        Ok(Some(json!({
            "content": content,
            "attempt_id": uuid_of(&a, "attempt_id").to_string(),
            "sha256": a["result_sha256"],
            "receipt_id": uuid_of(&a, "receipt_id").to_string(),
        })))
    }

    /// _accept_task: terminal acceptance of a non-root
    /// task (the root envelope completes only at merge).
    pub(crate) fn accept_task(
        &self,
        tx: &mut dyn ExternalTx,
        w: &Value,
        task: &Value,
    ) -> Result<(), WorkError> {
        if uuid_of(task, "id") == uuid_of(w, "root_task_id") {
            return Ok(());
        }
        if text(task, "status") == "completed" {
            return Ok(());
        }
        if text(task, "status") != "awaiting_review" {
            return Err(WorkError::store("Task is not reviewable"));
        }
        tx.update_task_row(
            text(w, "project_alias"),
            uuid_of(task, "id"),
            &json!({
                "status": "completed",
                "accepted_at": {"$now": true},
                "revision": {"$incr": 1},
            }),
        )?;
        Ok(())
    }

    /// _consume_review: consume the active review's native
    /// verdict exactly once.
    pub(crate) fn consume_review(
        &self,
        tx: &mut dyn ExternalTx,
        w: &mut Value,
    ) -> Result<bool, WorkError> {
        let review_id = opt_uuid(&w["state"], "active_review_id")
            .ok_or_else(|| WorkError::store("External workflow review binding changed"))?;
        let review = tx
            .review_row(review_id, LockMode::Update)?
            .filter(|review| text(review, "status") == "reviewing")
            .ok_or_else(|| WorkError::store("External workflow review binding changed"))?;
        let critic = self.task(tx, w, Some(uuid_of(&review, "reviewer_task_id")))?;
        let task = self.task(tx, w, Some(uuid_of(&review, "source_task_id")))?;
        let source = self
            .artifact(tx, w, &task)?
            .filter(|source| {
                source["assignment_id"] == review["source_assignment_id"]
                    && source["sha256"] == review["source_sha256"]
            })
            .ok_or_else(|| WorkError::store("External source changed while reviewing"))?;
        let result = match self.native_artifact(tx, w, &critic, None) {
            Ok(result) => result,
            Err(WorkError::Store { .. }) => {
                return self.retry_review(
                    tx,
                    w,
                    &review,
                    (&task, &source),
                    "Native reviewer result was oversized or did not match its immutable publication receipt.",
                    false,
                );
            }
            Err(error) => return Err(error),
        };
        let Some(result) = result else {
            if matches!(
                text(&critic, "status"),
                "failed"
                    | "needs_reconcile"
                    | "quota_blocked"
                    | "blocked_auth"
                    | "blocked_permission"
                    | "cancelled"
            ) {
                return self.retry_review(
                    tx,
                    w,
                    &review,
                    (&task, &source),
                    &format!(
                        "Native reviewer could not finish: {}",
                        text(&critic, "status")
                    ),
                    text(&critic, "status") != "cancelled",
                );
            }
            return Ok(false);
        };
        let target = validate_target(text(&review, "target_json"), text(&review, "target_sha256"))
            .map_err(WorkError::store)?;
        let verdict = match parse_verdict(
            text(&result, "content"),
            &target,
            text(&review, "target_sha256"),
        ) {
            Ok(verdict) => verdict,
            Err(_) => {
                return self.retry_review(
                    tx,
                    w,
                    &review,
                    (&task, &source),
                    "Native reviewer returned an invalid bound verdict.",
                    false,
                );
            }
        };
        let receipt = json!({
            "review_id": review_id.to_string(),
            "reviewer_task_id": uuid_of(&critic, "id").to_string(),
            "reviewer_attempt_id": result["attempt_id"],
            "reviewer_result_sha256": result["sha256"],
            "reconciliation_receipt_id": result["receipt_id"],
            "context_sha256": review["target_sha256"],
            "source_sha256": source["sha256"],
            "decision": verdict["decision"],
        });
        let status = match text(&verdict, "decision") {
            "approve" => "approved",
            "revise" => "revise",
            _ => "escalated",
        };
        tx.update_review_row(
            review_id,
            &json!({
                "status": status,
                "reviewer_attempt_id": result["attempt_id"],
                "reviewer_result_sha256": result["sha256"],
                "verdict": verdict,
                "receipt": receipt,
            }),
        )?;
        self.accept_task(tx, w, &critic)?;
        self.resolve_retry(
            tx,
            w,
            "reviewer_correction",
            &format!("review:{review_id}"),
            text(&result, "sha256"),
        )?;
        match text(&verdict, "decision") {
            "escalate" => {
                self.escalate(
                    tx,
                    w,
                    text(&verdict, "summary"),
                    true,
                    Some("review_verdict"),
                )?;
                Ok(true)
            }
            "revise" => self.revise(
                tx,
                w,
                text(&review, "target_kind"),
                &verdict,
                &source,
                ReviseOptions::default(),
            ),
            _ => {
                self.accept_task(tx, w, &task)?;
                self.resolve_retry(
                    tx,
                    w,
                    if text(&review, "target_kind") == "plan" {
                        "planning"
                    } else {
                        "review"
                    },
                    &format!("review:{review_id}"),
                    text(&result, "sha256"),
                )?;
                if text(&review, "target_kind") == "plan" {
                    w["state"]["approved_plan"] = json!({
                        "assignment_id": source["assignment_id"],
                        "sha256": source["sha256"],
                        "content": source["content"],
                    });
                    w["state"]["plan_review"] = receipt;
                    self.queue_author(tx, w, "implement", &source, None, None, None, None)?;
                } else {
                    w["state"]["code_review"] = receipt;
                    self.save(
                        tx,
                        w,
                        "Independent code review approved; trusted Jenkins verification is next.",
                        Some("checks"),
                        None,
                        None,
                    )?;
                }
                Ok(true)
            }
        }
    }

    /// _retry_review: requeue the same review with the
    /// failure as its correction, under the retry budget.
    /// Only the trusted terminal-state path in consume_review
    /// supplies infrastructure=true; malformed or
    /// receipt-mismatched output keeps reviewer-correction
    /// semantics regardless of its text.
    pub(crate) fn retry_review(
        &self,
        tx: &mut dyn ExternalTx,
        w: &mut Value,
        review: &Value,
        source_binding: (&Value, &Value),
        summary: &str,
        infrastructure: bool,
    ) -> Result<bool, WorkError> {
        let (task, source) = source_binding;
        let review_id = uuid_of(review, "review_id");
        if tx.task_attempt_active(uuid_of(review, "reviewer_task_id"))? {
            return Ok(false);
        }
        let critic = self.task(tx, w, Some(uuid_of(review, "reviewer_task_id")))?;
        if text(&critic, "status") == "cancelled" {
            self.escalate(tx, w, summary, true, None)?;
            return Ok(true);
        }
        let mut retry = int_of(&w["state"], "review_retries") + 1;
        if infrastructure {
            // Persist the wait before reserving an admission.
            // Coordinator restarts and repeated ticks cannot
            // spend retries or launch reviewers early.
            let now = tx.clock_now()?;
            let pending = w["state"]["review_retry_wait"].clone();
            if pending.is_null() {
                let retries = int_of(&w["state"], "review_retries").clamp(0, 6);
                let delay = std::cmp::min(300, 5 * 2i64.pow(retries as u32));
                w["state"]["review_retry_wait"] = json!({
                    "review_id": review_id.to_string(),
                    "not_before": format_iso(now + i128::from(delay) * 1_000_000_000),
                });
                self.save(
                    tx,
                    w,
                    "Review infrastructure unavailable; waiting before retry.",
                    None,
                    None,
                    None,
                )?;
                return Ok(true);
            }
            if pending["review_id"].as_str() != Some(review_id.to_string().as_str()) {
                return Err(WorkError::store("Review retry wait binding changed"));
            }
            let not_before = parse_ts(text(&pending, "not_before"))
                .ok_or_else(|| WorkError::store("Review retry wait timestamp is invalid"))?;
            if now < not_before {
                return Ok(false);
            }
            if let Some(state) = w["state"].as_object_mut() {
                state.remove("review_retry_wait");
            }
        }
        if !self.retry_events {
            if retry > AGENT_RETRY_LIMIT {
                self.escalate(tx, w, summary, !infrastructure, None)?;
                return Ok(true);
            }
        } else {
            let source_id = format!("reviewer:{review_id}");
            let evidence = sha256_canonical(&json!({
                "target": review["target_sha256"],
                "task_id": uuid_of(&critic, "id").to_string(),
                "attempt_id": critic["latest_attempt_id"]
                    .as_str()
                    .unwrap_or("None"),
                "summary": summary,
            }));
            let event = self.reserve_retry(
                tx,
                w,
                "reviewer_correction",
                &source_id,
                &evidence,
                &source_id,
                &[],
                None,
                &[],
                infrastructure,
            )?;
            let Some(event) = event else {
                return Ok(true);
            };
            retry = int_of(&event, "used");
        }
        tx.update_review_row(review_id, &json!({"status": "retry"}))?;
        self.queue_review(
            tx,
            w,
            task,
            source,
            text(review, "target_kind"),
            retry,
            Some(summary),
        )?;
        Ok(true)
    }
}
