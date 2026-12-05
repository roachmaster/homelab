use serde_json::{json, Value};
use uuid::Uuid;

use crate::execution_policy::sha256_canonical;
use crate::external_tx::ExternalTx;
use crate::external_workflow::{ExternalWorkflowStore, TERMINAL};
use crate::work_actors::Actor;
use crate::work_error::WorkError;
use crate::workflow::{coordinator_actor, int_of, text, uuid_of};

use super::*;

impl ExternalWorkflowStore {
    /// _revise: one bounded author revision from feedback.
    pub(crate) fn revise(
        &self,
        tx: &mut dyn ExternalTx,
        w: &mut Value,
        kind: &str,
        feedback: &Value,
        source: &Value,
        options: ReviseOptions,
    ) -> Result<bool, WorkError> {
        let key = if kind == "plan" {
            "plan_revisions"
        } else {
            "code_revisions"
        };
        let mut event = None;
        if !self.retry_events {
            if int_of(w, key) >= self.retry_limit(w, &format!("max_{key}"))? {
                self.escalate(
                    tx,
                    w,
                    &format!(
                        "The {kind} revision budget is exhausted. {}",
                        text(feedback, "summary")
                    ),
                    true,
                    None,
                )?;
                return Ok(true);
            }
        } else {
            self.retry_limit(w, &format!("max_{key}"))?;
            let retry_kind = options.retry_kind.unwrap_or_else(|| {
                if kind == "plan" {
                    "planning".to_string()
                } else {
                    "review".to_string()
                }
            });
            let source_id = options.source_id.unwrap_or_else(|| {
                let anchor = w["state"]["active_review_id"]
                    .as_str()
                    .unwrap_or_else(|| text(source, "assignment_id"));
                format!("review:{anchor}")
            });
            let evidence_digest = options.evidence_digest.unwrap_or_else(|| {
                sha256_canonical(&json!({
                    "source_sha256": source["sha256"],
                    "feedback": feedback,
                }))
            });
            let action_key = format!(
                "author:{}",
                sha256_canonical(&json!({
                    "source_id": source_id.clone(),
                    "source_sha256": source["sha256"],
                    "kind": retry_kind,
                }))
            );
            let reserved = self.reserve_retry(
                tx,
                w,
                &retry_kind,
                &source_id,
                &evidence_digest,
                &action_key,
                &options.passed_kinds,
                options.phase_id.as_deref(),
                &options.passed_phase_ids,
                false,
            )?;
            let Some(reserved) = reserved else {
                return Ok(true);
            };
            event = Some(reserved);
        }
        let next = int_of(w, key) + 1;
        w[key] = json!(next);
        self.queue_author(
            tx,
            w,
            if kind == "plan" { "plan" } else { "implement" },
            source,
            Some(feedback),
            event.as_ref(),
            None,
            None,
        )?;
        Ok(true)
    }

    /// _author_prompt: the exact claim-context instructions.
    pub(super) fn author_prompt(mode: &str) -> String {
        let common = "Verify the SHA-256 of the exact UTF-8 claim.external_context_json against claim.external_context_sha256, then parse it once. Follow its instructions, original request, approved plan and feedback at the supplied base_revision. Preserve existing work. Never merge main or manufacture process proofs, approvals, CI results or receipts.";
        if mode == "plan" {
            format!("{common} Return the full revised plan.")
        } else {
            format!("{common} Implement, verify and publish the authorized feature candidate. Return only JSON matching result_contract, with the actual commit, tree and supplied base_revision.")
        }
    }

    /// _queue_author: insert the author task, persist the
    /// phase, enqueue its v2 context, then clear the review
    /// bindings from state.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn queue_author(
        &self,
        tx: &mut dyn ExternalTx,
        w: &mut Value,
        mode: &str,
        source: &Value,
        feedback: Option<&Value>,
        retry_event: Option<&Value>,
        task_id: Option<Uuid>,
        summary: Option<&str>,
    ) -> Result<Uuid, WorkError> {
        let task_id = task_id.unwrap_or_else(Uuid::new_v4);
        let root = self.task(tx, w, Some(uuid_of(w, "root_task_id")))?;
        let recipe = w["snapshot"]["recipes"][if mode == "plan" {
            "author_plan"
        } else {
            "author_implement"
        }]
        .clone();
        let phase = if mode == "plan" {
            if feedback.is_some() {
                "plan_revision"
            } else {
                "plan"
            }
        } else if feedback.is_some() {
            "repair"
        } else {
            "implement"
        };
        w["active_task_id"] = json!(task_id.to_string());
        let mut prompt = Self::author_prompt(mode);
        if let Some(event) = retry_event {
            prompt += &format!(
                " The current {} failure event is {}; this is retry {} of {}. Retain that event identity across revisions.",
                text(event, "kind").replace('_', " "),
                text(event, "event_id"),
                int_of(event, "used"),
                int_of(event, "limit"),
            );
        }
        let base = w["state"]["base_revision"]
            .as_str()
            .unwrap_or_else(|| text(&root, "base_revision"))
            .to_string();
        self.insert_task(
            tx,
            w,
            task_id,
            mode,
            text(w, "author_profile"),
            &recipe,
            &prompt,
            text(&root, "acceptance_criteria"),
            &base,
            "author",
        )?;
        if root["task_kind"].as_str() == Some("defect") {
            tx.update_task_row(
                text(w, "project_alias"),
                task_id,
                &json!({"task_kind": "defect", "defect": root["defect"]}),
            )?;
        }
        let default_summary = format!(
            "{} {} queued from the reviewed artifact.",
            text(w, "author_profile"),
            if feedback.is_some() {
                "revision"
            } else {
                "implementation"
            }
        );
        self.save(
            tx,
            w,
            summary.unwrap_or(&default_summary),
            Some(phase),
            Some(task_id),
            None,
        )?;
        let mut context = json!({
            "version": 2,
            "workflow_id": uuid_of(w, "workflow_id").to_string(),
            "stage": mode,
            "request_prompt": root["prompt"],
            "acceptance_criteria": root["acceptance_criteria"],
            "approved_plan": w["state"]["approved_plan"],
            "previous_artifact": {
                "assignment_id": source["assignment_id"],
                "sha256": source["sha256"],
                "content": source["content"],
            },
            "feedback": feedback,
            "base_revision": base,
            "result_contract": if mode == "implement" {
                json!({
                    "version": 1,
                    "candidate_commit": "40 lowercase hex",
                    "candidate_tree": "40 lowercase hex",
                    "base_revision": "the supplied base_revision",
                    "summary": "bounded implementation report",
                    "source_branch": "optional Git feature branch name",
                })
            } else {
                json!("Full revised plan text")
            },
        });
        crate::defect::merge_defect_context(&mut context, &root);
        let assignment = self.enqueue_ext(
            tx,
            text(w, "project_alias"),
            task_id,
            text(w, "author_profile"),
            &context,
        )?;
        state_pop(w, "active_review_id");
        state_pop(w, "candidate");
        state_pop(w, "code_review");
        state_pop(w, "candidate_source");
        tx.update_workflow_state(uuid_of(w, "workflow_id"), &w["state"].clone(), None)?;
        Ok(assignment)
    }

    /// _delivery_request: the verify/merge action request
    /// bound to the reviewed candidate.
    pub(super) fn delivery_request(&self, w: &Value) -> Value {
        let candidate = w["state"]["candidate"].clone();
        let mut request = candidate.clone();
        request["candidate"] = candidate.clone();
        request["base_revision"] = candidate["integration_base"].clone();
        request["source_task_id"] = json!(uuid_of(w, "active_task_id").to_string());
        if let Some(source) = w["state"]["candidate_source"].as_object() {
            for (key, value) in source {
                request[key] = value.clone();
            }
        }
        request["approved_plan_sha256"] = w["state"]["approved_plan"]["sha256"].clone();
        request["plan_review"] = w["state"]["plan_review"].clone();
        request["code_review"] = w["state"]["code_review"].clone();
        request
    }

    /// _consume_verification: the verify action's terminal
    /// result, with the protected stage observation closing
    /// passed retry kinds.
    pub(crate) fn consume_verification(
        &self,
        tx: &mut dyn ExternalTx,
        w: &mut Value,
    ) -> Result<bool, WorkError> {
        let request = self.delivery_request(w);
        let a = self.action(
            tx,
            w,
            "verify",
            text(&w["state"]["candidate"], "candidate_commit"),
            &request,
        )?;
        if !matches!(text(&a, "status"), "completed" | "failed") {
            return Ok(false);
        }
        let result = a["result"].clone();
        let receipt = result["receipt"].clone();
        let candidate = w["state"]["candidate"].clone();
        let mut observation = None;
        if self.retry_events {
            let observed = match &self.verification {
                Some(port) => port.verified_stage_observation(w, &a, &receipt),
                None => Err("verification port unavailable".to_string()),
            };
            match observed {
                Ok(value) => observation = Some(value),
                Err(_) => {
                    self.escalate(
                        tx,
                        w,
                        "Trusted verification lacks exact source-bound stopped stage evidence; no repair attempt was admitted.",
                        true,
                        None,
                    )?;
                    return Ok(true);
                }
            }
        }
        if text(&a, "status") == "failed" {
            if receipt["cleanup_confirmed"].as_bool() != Some(true) {
                self.cleanup_action(tx, w, &a)?;
                self.escalate(
                    tx,
                    w,
                    "Trusted verification failed without confirmed process cleanup; no repair attempt was admitted.",
                    true,
                    None,
                )?;
                return Ok(true);
            }
            if let Some(observation) = &observation {
                if observation["failure_kind"].is_null() {
                    let scope = self.retry_scope(w)?;
                    for kind in string_list(&observation["passed_kinds"]) {
                        tx.resolve_verified(
                            &scope,
                            &kind,
                            &format!("delivery:{}", uuid_of(&a, "action_id")),
                            text(observation, "stage_evidence_digest"),
                            None,
                        )?;
                    }
                    self.escalate(
                        tx,
                        w,
                        "All protected phases passed but Jenkins did not report SUCCESS. The terminal delivery mismatch requires reconciliation; no source repair was admitted.",
                        true,
                        None,
                    )?;
                    return Ok(true);
                }
            }
            self.cleanup_action(tx, w, &a)?;
            let source_task = self.task(tx, w, None)?;
            let source = self
                .artifact(tx, w, &source_task)?
                .ok_or_else(|| WorkError::store("External author artifact disappeared"))?;
            let options = match &observation {
                None => ReviseOptions::default(),
                Some(observation) => ReviseOptions {
                    retry_kind: Some(
                        observation["failure_kind"]
                            .as_str()
                            .unwrap_or("verification")
                            .to_string(),
                    ),
                    source_id: Some(format!("delivery:{}", uuid_of(&a, "action_id"))),
                    evidence_digest: Some(text(observation, "stage_evidence_digest").to_string()),
                    passed_kinds: string_list(&observation["passed_kinds"]),
                    phase_id: Some(
                        observation["phase_id"]
                            .as_str()
                            .unwrap_or("verification")
                            .to_string(),
                    ),
                    passed_phase_ids: string_list(&observation["passed_phase_ids"]),
                },
            };
            return self.revise(
                tx,
                w,
                "code",
                &json!({
                    "summary": format!(
                        "Trusted verification failed: {}",
                        text(&result, "summary")
                    ),
                    "findings": [],
                }),
                &source,
                options,
            );
        }
        if [
            "candidate_commit",
            "candidate_tree",
            "gate_manifest_sha256",
            "branch_scope",
        ]
        .iter()
        .any(|key| receipt[*key] != candidate[*key])
            || receipt["result"].as_str() != Some("SUCCESS")
            || receipt["cleanup_confirmed"].as_bool() != Some(true)
        {
            return Err(WorkError::store(
                "Jenkins receipt is not bound to the approved exact source",
            ));
        }
        if let Some(observation) = &observation {
            let scope = self.retry_scope(w)?;
            for kind in string_list(&observation["passed_kinds"]) {
                tx.resolve_verified(
                    &scope,
                    &kind,
                    &format!("delivery:{}", uuid_of(&a, "action_id")),
                    text(observation, "stage_evidence_digest"),
                    None,
                )?;
            }
        }
        w["state"]["verification"] = receipt;
        self.save(
            tx,
            w,
            "Independent review and exact-source Jenkins checks passed; trusted merge is starting.",
            Some("merging"),
            None,
            None,
        )?;
        Ok(true)
    }

    /// _consume_merge: the merge action's verified receipt
    /// completes the workflow and the root envelope.
    pub(crate) fn consume_merge(
        &self,
        tx: &mut dyn ExternalTx,
        w: &mut Value,
    ) -> Result<bool, WorkError> {
        let mut request = self.delivery_request(w);
        request["verification"] = w["state"]["verification"].clone();
        let a = self.action(
            tx,
            w,
            "merge",
            text(&w["state"]["candidate"], "candidate_commit"),
            &request,
        )?;
        if !matches!(text(&a, "status"), "completed" | "failed") {
            return Ok(false);
        }
        let result = a["result"].clone();
        let receipt = result["receipt"].clone();
        if text(&result, "status") == "main_changed" {
            return self.request_integration_refresh(tx, w, &a);
        }
        let candidate = w["state"]["candidate"].clone();
        if text(&result, "status") != "merged"
            || receipt["merge_commit"] != candidate["candidate_commit"]
            || receipt["candidate_tree"] != candidate["candidate_tree"]
            || receipt["expected_main"] != candidate["integration_base"]
        {
            self.escalate(
                tx,
                w,
                &format!(
                    "Trusted merge could not be verified: {}",
                    text(&result, "summary")
                ),
                true,
                None,
            )?;
            return Ok(true);
        }
        self.resolve_retry(
            tx,
            w,
            "merge",
            &format!("delivery:{}", uuid_of(&a, "action_id")),
            &sha256_canonical(&receipt),
        )?;
        w["state"]["merge_receipt"] = receipt.clone();
        w["enabled"] = json!(false);
        self.save(
            tx,
            w,
            "The exact reviewed and Jenkins-verified candidate is on main.",
            Some("completed"),
            None,
            None,
        )?;
        let root = self.task(tx, w, Some(uuid_of(w, "root_task_id")))?;
        if !root["latest_attempt_id"].is_null()
            || text(&root, "agent_profile") != text(w, "author_profile")
        {
            return Err(WorkError::store("Root external envelope identity changed"));
        }
        let mut set = json!({
            "status": "completed",
            "cancelled_at": null,
            "revision": {"$incr": 1},
        });
        if root["accepted_at"].is_null() {
            set["accepted_at"] = json!({"$now": true});
        }
        tx.update_task_row(text(w, "project_alias"), uuid_of(&root, "id"), &set)?;
        let evidence = json!({
            "workflow_id": uuid_of(w, "workflow_id").to_string(),
            "phase": "completed",
            "summary": "Trusted exact-source merge completed the external assignment.",
            "status": "completed",
            "base_revision": root["revision"],
            "revision": int_of(&root, "revision") + 1,
            "delivery_action_id": uuid_of(&a, "action_id").to_string(),
            "candidate_commit": candidate["candidate_commit"],
            "candidate_tree": candidate["candidate_tree"],
            "gate_manifest_sha256": candidate["gate_manifest_sha256"],
            "merge_commit": receipt["merge_commit"],
        });
        tx.insert_event(
            text(w, "project_alias"),
            uuid_of(&root, "id"),
            "completed",
            evidence,
            &coordinator_actor(),
            None,
            None,
            false,
        )?;
        self.resolve_open_retries(tx, w)?;
        Ok(true)
    }

    /// _request_integration_refresh: main drift invalidates
    /// checked source, not the author's completed work.
    pub(crate) fn request_integration_refresh(
        &self,
        tx: &mut dyn ExternalTx,
        w: &mut Value,
        action: &Value,
    ) -> Result<bool, WorkError> {
        if self.retry_events {
            let event = self.reserve_retry(
                tx,
                w,
                "merge",
                &format!("delivery:{}", uuid_of(action, "action_id")),
                &sha256_canonical(&action["result"]),
                &format!("prepare-refresh:{}", uuid_of(action, "action_id")),
                &[],
                None,
                &[],
                false,
            )?;
            if event.is_none() {
                return Ok(true);
            }
        } else {
            let used = int_of(&w["state"], "trusted_main_refreshes");
            if used + int_of(w, "code_revisions") >= self.retry_limit(w, "max_code_revisions")? {
                self.escalate(
                    tx,
                    w,
                    "The bounded main integration budget is exhausted.",
                    true,
                    None,
                )?;
                return Ok(true);
            }
            w["state"]["trusted_main_refreshes"] = json!(used + 1);
        }
        w["state"]["prepare_refresh_epoch"] = json!(uuid_of(action, "action_id").to_string());
        for key in [
            "candidate",
            "candidate_source",
            "code_review",
            "verification",
            "active_review_id",
        ] {
            state_pop(w, key);
        }
        self.save(
            tx,
            w,
            "Main advanced; trusted preparation will integrate the preserved author artifact and repeat independent review and exact-source CI.",
            Some("repair"),
            None,
            None,
        )?;
        Ok(true)
    }

    /// _request_rebase: park the preserved implementation
    /// for a bounded rebase onto the new trusted base.
    pub(crate) fn request_rebase(
        &self,
        tx: &mut dyn ExternalTx,
        w: &mut Value,
        summary: &str,
        action: Option<&Value>,
    ) -> Result<bool, WorkError> {
        if !self.retry_events
            && int_of(w, "code_revisions") >= self.retry_limit(w, "max_code_revisions")?
        {
            self.escalate(
                tx,
                w,
                &format!("The bounded source/revision budget is exhausted. {summary}"),
                true,
                None,
            )?;
            return Ok(true);
        }
        if let Some(action) = action {
            w["state"]["pending_rebase_cause"] = json!({
                "source_id": format!("delivery:{}", uuid_of(action, "action_id")),
                "digest": sha256_canonical(&action["result"]),
            });
            w["state"]["prepare_refresh_epoch"] = json!(uuid_of(action, "action_id").to_string());
        }
        state_pop(w, "base_revision");
        w["state"]["pending_rebase"] = json!(summary.chars().take(2048).collect::<String>());
        self.save(
            tx,
            w,
            "Main changed; selecting the new trusted source before bounded rebase.",
            Some("repair"),
            None,
            None,
        )?;
        Ok(true)
    }

    /// _escalate: retain the evidence, bound the public
    /// reason, close the retry scope.
    pub(crate) fn escalate(
        &self,
        tx: &mut dyn ExternalTx,
        w: &mut Value,
        reason: &str,
        cancel_children: bool,
        cause: Option<&str>,
    ) -> Result<(), WorkError> {
        let root = self.task(tx, w, Some(uuid_of(w, "root_task_id")))?;
        let phase = text(w, "phase");
        if !TERMINAL.contains(&phase)
            && phase != "merging"
            && matches!(text(&root, "status"), "cancelled" | "cancel_requested")
        {
            self.cancel_locked(
                tx,
                w,
                "Root workflow task was cancelled.",
                &coordinator_actor(),
                "workflow_cancelled",
            )?;
            return Ok(());
        }
        if cancel_children {
            self.cancel_children(tx, w, &coordinator_actor(), "workflow_cancelled")?;
        }
        let safe: String = reason
            .chars()
            .filter(|ch| !ch.is_control() || matches!(ch, '\r' | '\n' | '\t'))
            .collect();
        let bounded = truncate_bytes(&safe, 2048);
        let code = crate::work_events::escalation_cause(reason, cause).map_err(WorkError::store)?;
        w["enabled"] = json!(false);
        w["state"]["escalation_reason"] = json!(bounded);
        self.save(
            tx,
            w,
            &bounded,
            Some("escalated"),
            None,
            Some(&json!({"escalation_cause": code})),
        )?;
        self.resolve_open_retries(tx, w)?;
        Ok(())
    }

    /// _cancel_children: cancel every live child task and
    /// fail open delivery actions, queueing verify cleanups.
    pub(crate) fn cancel_children(
        &self,
        tx: &mut dyn ExternalTx,
        w: &Value,
        actor: &Actor,
        cause: &str,
    ) -> Result<(), WorkError> {
        let workflow_id = uuid_of(w, "workflow_id");
        let project = text(w, "project_alias");
        for task in tx.workflow_tasks_locked(workflow_id)? {
            let task_id = uuid_of(&task, "id");
            let status = if tx.task_attempt_active(task_id)? {
                "cancel_requested"
            } else {
                "cancelled"
            };
            tx.update_task_row(
                project,
                task_id,
                &json!({
                    "status": status,
                    "cancelled_at": if status == "cancelled" {
                        json!({"$now": true})
                    } else {
                        Value::Null
                    },
                    "revision": {"$incr": 1},
                }),
            )?;
            tx.insert_event(
                project,
                task_id,
                status,
                json!({
                    "base_revision": task["revision"],
                    "revision": int_of(&task, "revision") + 1,
                    "workflow_id": workflow_id.to_string(),
                }),
                actor,
                Some(cause),
                None,
                false,
            )?;
        }
        let cleanup = tx.verify_actions(workflow_id)?;
        tx.fail_open_actions(
            workflow_id,
            &json!({
                "status": "failed",
                "receipt": {},
                "summary": "Workflow admission stopped before delivery completed.",
            }),
        )?;
        for action in &cleanup {
            self.cleanup_action(tx, w, action)?;
        }
        Ok(())
    }

    /// _cancel_locked: the shared cancel body (public
    /// cancel, step observation, escalation reroute).
    pub(crate) fn cancel_locked(
        &self,
        tx: &mut dyn ExternalTx,
        w: &mut Value,
        note: &str,
        actor: &Actor,
        cause: &str,
    ) -> Result<bool, WorkError> {
        if text(w, "phase") == "merging" {
            return Err(WorkError::rejected(409, "not_cancellable"));
        }
        if TERMINAL.contains(&text(w, "phase")) {
            return Ok(false);
        }
        self.cancel_children(tx, w, actor, cause)?;
        w["enabled"] = json!(false);
        self.save(tx, w, note, Some("cancelled"), None, None)?;
        self.resolve_open_retries(tx, w)?;
        Ok(true)
    }
}
