use super::*;

impl WorkerStorePort for SagaWorkerStore {
    fn advertise(
        &mut self,
        worker_id: &str,
        incarnation: &str,
        projects: &[AdvertisedProject],
        profiles: &[AdvertisedProfile],
        policy_digest: &str,
    ) -> Result<(), WorkerError> {
        *self.advertised.lock().unwrap_or_else(|p| p.into_inner()) = profiles.to_vec();
        let mut db = lock_db(&self.db);
        db.readiness
            .retain(|row| row.get("worker_id").and_then(Value::as_str) != Some(worker_id));
        let project_names: Vec<String> = projects.iter().map(|p| p.alias.clone()).collect();
        let profile_docs: Vec<Value> = profiles
            .iter()
            .map(|p| {
                json!({
                    "alias": p.alias,
                    "backend": p.backend,
                    "model": p.model,
                    "modes": p.modes,
                })
            })
            .collect();
        db.readiness.push(json!({
            "worker_id": worker_id,
            "incarnation": incarnation,
            "policy_digest": policy_digest,
            "projects": project_names,
            "profiles": profile_docs,
        }));
        Ok(())
    }

    fn claim(
        &mut self,
        worker_id: &str,
        incarnation: &str,
        allowed_profiles: &[String],
    ) -> Result<Option<Lease>, WorkerError> {
        let mut db = lock_db(&self.db);
        let snapshot = db.clone();
        let result = (|| -> Result<Option<Lease>, WorkerError> {
            let mut candidate_key: Option<(String, Value)> = None;
            for (task_key, row) in &db.tasks {
                if row["status"].as_str() != Some("queued") {
                    continue;
                }
                let profile_alias = row["agent_profile"].as_str().unwrap_or("");
                if !allowed_profiles.iter().any(|p| p == profile_alias) {
                    continue;
                }
                let mode = row["mode"].as_str().unwrap_or("plan");
                let recipe = match self.resolve_recipe(row, profile_alias, mode) {
                    Ok(r) => r,
                    Err(_) => continue,
                };
                let model = recipe["model"].as_str().unwrap_or("");
                if !self.profile_model_advertised(profile_alias, model, mode) {
                    continue;
                }
                candidate_key = Some((task_key.clone(), recipe));
                break;
            }
            let Some((task_key, recipe)) = candidate_key else {
                return Ok(None);
            };
            let task = db.tasks[&task_key].clone();
            let task_id_str = task
                .get("task_id")
                .or_else(|| task.get("id"))
                .and_then(Value::as_str)
                .unwrap_or(&task_key)
                .to_string();
            let task_uuid = Uuid::parse_str(&task_id_str)
                .map_err(|_| WorkerError::Protocol(format!("non-UUID task_id {task_id_str}")))?;
            let project_alias = task["project_alias"]
                .as_str()
                .unwrap_or("homelab")
                .to_string();
            let base_revision = task["base_revision"]
                .as_str()
                .unwrap_or("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")
                .to_string();
            let mode = task["mode"].as_str().unwrap_or("plan").to_string();
            let agent_profile = task["agent_profile"]
                .as_str()
                .unwrap_or("codex-author")
                .to_string();
            let prompt = task["prompt"]
                .as_str()
                .unwrap_or("Execute task")
                .to_string();
            let acceptance_criteria = task["acceptance_criteria"]
                .as_str()
                .unwrap_or("All gates pass")
                .to_string();
            let task_kind = task["task_kind"].as_str().unwrap_or("feature").to_string();
            let defect = task.get("defect").cloned().filter(|v| !v.is_null());

            let attempt_uuid = Uuid::new_v4();
            let attempt_id = attempt_uuid.to_string();
            let attempt_token = Uuid::new_v4().to_string();
            let unit = unit_name(&attempt_id)?;
            let now = db.now_iso();
            let current_rev = task["revision"].as_i64().unwrap_or(1);
            let new_rev = current_rev + 1;
            let prior_attempts = db
                .attempts
                .values()
                .filter(|a| a["task_id"].as_str() == Some(task_id_str.as_str()))
                .count() as i64;
            let attempt_no = prior_attempts + 1;

            let lease = Lease {
                task_id: task_id_str.clone(),
                project_alias: project_alias.clone(),
                base_revision: base_revision.clone(),
                mode: mode.clone(),
                agent_profile: agent_profile.clone(),
                prompt,
                acceptance_criteria,
                recipe: recipe.clone(),
                attempt_id: attempt_id.clone(),
                attempt_token: attempt_token.clone(),
                worker_id: worker_id.to_string(),
                incarnation: incarnation.to_string(),
                lease_expires_at: "2026-11-27T04:00:00Z".to_string(),
                deadline_at: "2026-11-27T06:00:00Z".to_string(),
                unit_name: unit.clone(),
                task_kind,
                defect,
                resume_workspace_digest: parse_uuid_field(&task, "resume_workspace_digest"),
                resume_attempt_id: parse_uuid_field(&task, "resume_attempt_id"),
                plan_decision_id: parse_uuid_field(&task, "plan_decision_id"),
                feedback_id: parse_uuid_field(&task, "feedback_id"),
                feedback_sha256: parse_uuid_field(&task, "feedback_sha256"),
                repair_source_review_id: parse_uuid_field(&task, "repair_source_review_id"),
                repair_candidate_commit: parse_uuid_field(&task, "repair_candidate_commit"),
                scope_plan_decision_id: parse_uuid_field(&task, "scope_plan_decision_id"),
                parent_task_id: parse_uuid_field(&task, "parent_task_id"),
                workflow_id: parse_uuid_field(&task, "workflow_id"),
                workflow_review_id: parse_uuid_field(&task, "workflow_review_id"),
                review_target_sha256: parse_uuid_field(&task, "review_target_sha256"),
                workflow_feedback_review_id: parse_uuid_field(&task, "workflow_feedback_review_id"),
                workflow_feedback_sha256: parse_uuid_field(&task, "workflow_feedback_sha256"),
            };
            validate_lease(&lease)?;

            let recipe_digest = task["recipe_digest"]
                .as_str()
                .map(str::to_string)
                .unwrap_or_else(|| forge_work::execution_policy::sha256_canonical(&recipe));
            if let Some(row) = db.tasks.get_mut(&task_key) {
                row["status"] = json!("running");
                row["revision"] = json!(new_rev);
                row["attempt_id"] = json!(attempt_id);
                row["latest_attempt_id"] = json!(attempt_id);
                row["pinned_recipe"] = recipe.clone();
                row["recipe_digest"] = json!(recipe_digest);
                row["updated_at"] = json!(now);
            }
            db.attempts.insert(
                attempt_id.clone(),
                json!({
                    "id": attempt_id,
                    "attempt_id": attempt_id,
                    "attempt_token": attempt_token,
                    "attempt_no": attempt_no,
                    "task_id": task_id_str,
                    "project_alias": project_alias,
                    "base_revision": base_revision,
                    "worker_id": worker_id,
                    "incarnation": incarnation,
                    "unit_name": unit,
                    "agent_profile": agent_profile,
                    "recipe": recipe,
                    "pinned_recipe": recipe,
                    "recipe_digest": recipe_digest,
                    "phase": "running",
                    "reservation_active": true,
                    "status": "running",
                    "outcome": Value::Null,
                    "summary": Value::Null,
                    "started_at": now,
                    "finished_at": Value::Null,
                    "published_at": Value::Null,
                    "lease_expired": false,
                    "deadline_exceeded": false,
                    "needs_reconcile": false,
                    "reconciled": false,
                    "result_chunks": [],
                    "result_text": "",
                }),
            );
            record_event(
                &mut db,
                &project_alias,
                task_uuid,
                "started",
                json!({
                    "attempt_id": attempt_id,
                    "attempt_no": attempt_no,
                    "worker_id": worker_id,
                    "agent_profile": agent_profile,
                    "revision": new_rev,
                }),
                &Actor::new(ActorKind::Worker, worker_id),
                None,
                None,
                false,
            );
            Ok(Some(lease))
        })();
        if result.is_err() {
            *db = snapshot;
        }
        result
    }

    fn renew(&mut self, lease: &Lease) -> Result<bool, WorkerError> {
        Ok(self.renew_status(lease, None)? == RenewStatus::Renewed)
    }

    fn renew_status(
        &mut self,
        lease: &Lease,
        _progress_signal: Option<&str>,
    ) -> Result<RenewStatus, WorkerError> {
        let db = lock_db(&self.db);
        Self::verify_token(&db, lease)?;
        let Some(task) = db.tasks.get(&lease.task_id) else {
            return Ok(RenewStatus::TaskGone);
        };
        let attempt = &db.attempts[&lease.attempt_id];
        if task["cancel_requested"].as_bool() == Some(true)
            || task["status"].as_str() == Some("cancelled")
        {
            return Ok(RenewStatus::TaskCancelled);
        }
        if attempt["deadline_exceeded"].as_bool() == Some(true) {
            return Ok(RenewStatus::DeadlineExceeded);
        }
        if attempt["lease_expired"].as_bool() == Some(true) {
            return Ok(RenewStatus::LeaseExpired);
        }
        Ok(RenewStatus::Renewed)
    }

    fn renew_deadline(
        &mut self,
        lease: &Lease,
        progress_signal: Option<&str>,
    ) -> Result<Option<RenewDeadline>, WorkerError> {
        let status = self.renew_status(lease, progress_signal)?;
        Ok(Some(RenewDeadline {
            status,
            deadline_at: (status == RenewStatus::Renewed).then(|| lease.deadline_at.clone()),
            extended: false,
        }))
    }

    fn checkpoint(&mut self, lease: &Lease, summary: &str) -> Result<(), WorkerError> {
        let mut db = lock_db(&self.db);
        Self::verify_token(&db, lease)?;
        let task_uuid = Uuid::parse_str(&lease.task_id)
            .map_err(|_| WorkerError::Protocol("invalid task_id".into()))?;
        record_event(
            &mut db,
            &lease.project_alias,
            task_uuid,
            "checkpoint",
            json!({
                "attempt_id": lease.attempt_id,
                "summary": summary,
            }),
            &Actor::new(ActorKind::Worker, &lease.worker_id),
            None,
            None,
            false,
        );
        Ok(())
    }

    fn report_progress(
        &mut self,
        lease: &Lease,
        sequence: i32,
        kind: &str,
        summary: &str,
    ) -> Result<(), WorkerError> {
        let mut db = lock_db(&self.db);
        Self::verify_token(&db, lease)?;
        let task_uuid = Uuid::parse_str(&lease.task_id)
            .map_err(|_| WorkerError::Protocol("invalid task_id".into()))?;
        record_event(
            &mut db,
            &lease.project_alias,
            task_uuid,
            "checkpoint",
            json!({
                "attempt_id": lease.attempt_id,
                "progress_sequence": sequence,
                "progress_kind": kind,
                "summary": summary,
            }),
            &Actor::new(ActorKind::Worker, &lease.worker_id),
            None,
            None,
            false,
        );
        Ok(())
    }

    fn append_result(
        &mut self,
        lease: &Lease,
        index: i32,
        content: &str,
    ) -> Result<(), WorkerError> {
        let mut db = lock_db(&self.db);
        Self::verify_token(&db, lease)?;
        if let Some(attempt) = db.attempts.get_mut(&lease.attempt_id) {
            if let Some(chunks) = attempt["result_chunks"].as_array_mut() {
                chunks.push(json!({"index": index, "content": content}));
            }
            let mut joined = attempt["result_text"].as_str().unwrap_or("").to_string();
            joined.push_str(content);
            attempt["result_text"] = json!(joined);
        }
        Ok(())
    }

    fn publish(
        &mut self,
        lease: &Lease,
        outcome: &str,
        manifest: Option<&ResultManifest>,
        usage: Option<Value>,
        summary: &str,
        stop_proof: &StopProof,
        failure_cause: Option<&str>,
    ) -> Result<Option<PublishReceipt>, WorkerError> {
        let mut db = lock_db(&self.db);
        let snapshot = db.clone();
        let result = (|| -> Result<Option<PublishReceipt>, WorkerError> {
            Self::verify_token(&db, lease)?;
            let kind = EventKind::parse(outcome).ok_or_else(|| {
                WorkerError::Protocol(format!("unsupported publish outcome: {outcome}"))
            })?;
            let deadline_exceeded = db
                .attempts
                .get(&lease.attempt_id)
                .and_then(|a| a["deadline_exceeded"].as_bool())
                .unwrap_or(false);
            let cause = if outcome == "needs_reconcile" && deadline_exceeded {
                Some("deadline_exceeded")
            } else {
                default_cause_for_outcome(outcome, failure_cause, summary)
            };
            if kind.requires_cause() {
                let Some(cause_str) = cause else {
                    return Err(WorkerError::Protocol(format!(
                        "event {outcome} requires structured cause"
                    )));
                };
                let parsed = Cause::parse(cause_str).ok_or_else(|| {
                    WorkerError::Protocol(format!("unknown structured cause {cause_str}"))
                })?;
                if !parsed.allowed_for(kind) {
                    return Err(WorkerError::Protocol(format!(
                        "cause {cause_str} not allowed for {outcome}"
                    )));
                }
            }
            let task_uuid = Uuid::parse_str(&lease.task_id)
                .map_err(|_| WorkerError::Protocol("invalid task_id".into()))?;
            let now = db.now_iso();
            let current_rev = db
                .tasks
                .get(&lease.task_id)
                .and_then(|t| t["revision"].as_i64())
                .ok_or_else(|| WorkerError::Protocol("task missing at publish".into()))?;
            let new_rev = current_rev + 1;
            let needs_reconcile = outcome == "needs_reconcile" || !stop_proof.scope_stopped;
            let proof_json = json!({
                "unit_name": stop_proof.unit_name,
                "scope_stopped": stop_proof.scope_stopped,
                "source": stop_proof.source,
                "checked_at": stop_proof.checked_at,
            });
            let manifest_json = manifest.map(|m| {
                json!({
                    "sha256": m.sha256,
                    "byte_count": m.byte_count,
                    "chunk_count": m.chunk_count,
                })
            });

            if let Some(task) = db.tasks.get_mut(&lease.task_id) {
                task["status"] = json!(outcome);
                task["revision"] = json!(new_rev);
                task["attempt_id"] = json!(lease.attempt_id);
                task["latest_attempt_id"] = json!(lease.attempt_id);
                task["attempt_outcome"] = json!(outcome);
                task["outcome_summary"] = json!(summary);
                task["result_manifest"] = manifest_json.clone().unwrap_or(Value::Null);
                task["updated_at"] = json!(now);
                if outcome == "cancelled" {
                    task["cancelled_at"] = json!(now);
                }
            }
            if let Some(attempt) = db.attempts.get_mut(&lease.attempt_id) {
                attempt["phase"] = json!(if stop_proof.scope_stopped {
                    "stopped"
                } else {
                    "running"
                });
                attempt["reservation_active"] = json!(!stop_proof.scope_stopped);
                attempt["status"] = json!(outcome);
                attempt["outcome"] = json!(outcome);
                attempt["summary"] = json!(summary);
                attempt["outcome_summary"] = json!(summary);
                attempt["finished_at"] = json!(now);
                attempt["published_at"] = json!(now);
                attempt["stop_proof"] = proof_json.clone();
                attempt["usage"] = usage.clone().unwrap_or(Value::Null);
                attempt["result_manifest"] = manifest_json.unwrap_or(Value::Null);
                attempt["needs_reconcile"] = json!(needs_reconcile);
                attempt["reconciled"] = json!(false);
                if let Some(c) = cause {
                    attempt["cause"] = json!(c);
                }
            }
            record_event(
                &mut db,
                &lease.project_alias,
                task_uuid,
                outcome,
                json!({
                    "attempt_id": lease.attempt_id,
                    "revision": new_rev,
                    "summary": summary,
                    "stop_proof": proof_json,
                }),
                &Actor::new(ActorKind::Worker, &lease.worker_id),
                cause,
                Some(summary),
                false,
            );
            let outcome_digest =
                sha256_hex(format!("{}:{outcome}:{summary}", lease.attempt_id).as_bytes());
            Ok(Some(PublishReceipt {
                task_id: lease.task_id.clone(),
                project_alias: lease.project_alias.clone(),
                attempt_id: lease.attempt_id.clone(),
                outcome: outcome.to_string(),
                outcome_digest,
                revision: new_rev,
                status: outcome.to_string(),
                result: manifest.map(|m| PublishResult {
                    attempt_id: lease.attempt_id.clone(),
                    sha256: m.sha256.clone(),
                    byte_count: m.byte_count,
                    chunk_count: m.chunk_count,
                }),
            }))
        })();
        if result.is_err() {
            *db = snapshot;
        }
        result
    }

    fn record_stop(
        &mut self,
        lease: &Lease,
        stop_proof: &StopProof,
        summary: &str,
        cause: &str,
    ) -> Result<(), WorkerError> {
        let mut db = lock_db(&self.db);
        let snapshot = db.clone();
        let result = (|| -> Result<(), WorkerError> {
            Self::verify_token(&db, lease)?;
            let task_uuid = Uuid::parse_str(&lease.task_id)
                .map_err(|_| WorkerError::Protocol("invalid task_id".into()))?;
            let now = db.now_iso();
            let cancel_requested = db
                .tasks
                .get(&lease.task_id)
                .and_then(|t| t["cancel_requested"].as_bool())
                .unwrap_or(false);
            let current_rev = db
                .tasks
                .get(&lease.task_id)
                .and_then(|t| t["revision"].as_i64())
                .unwrap_or(1);
            let new_rev = current_rev + 1;
            let (outcome, event_cause) = if cancel_requested && stop_proof.scope_stopped {
                ("cancelled", "operator_request")
            } else {
                let normalized = match cause {
                    "deadline_exceeded" => "deadline_exceeded",
                    "lease_lost" => "lease_lost",
                    "interrupted" => "interrupted",
                    _ => "scope_stopped",
                };
                ("needs_reconcile", normalized)
            };
            let kind = EventKind::parse(outcome)
                .ok_or_else(|| WorkerError::Protocol(format!("invalid outcome {outcome}")))?;
            let parsed_cause = Cause::parse(event_cause)
                .ok_or_else(|| WorkerError::Protocol(format!("invalid cause {event_cause}")))?;
            if !parsed_cause.allowed_for(kind) {
                return Err(WorkerError::Protocol(format!(
                    "cause {event_cause} not allowed for {outcome}"
                )));
            }
            let proof_json = json!({
                "unit_name": stop_proof.unit_name,
                "scope_stopped": stop_proof.scope_stopped,
                "source": stop_proof.source,
                "checked_at": stop_proof.checked_at,
            });
            if let Some(task) = db.tasks.get_mut(&lease.task_id) {
                task["status"] = json!(outcome);
                task["revision"] = json!(new_rev);
                task["attempt_id"] = json!(lease.attempt_id);
                task["attempt_outcome"] = json!(outcome);
                task["outcome_summary"] = json!(summary);
                task["updated_at"] = json!(now);
                if outcome == "cancelled" {
                    task["cancelled_at"] = json!(now);
                }
            }
            if let Some(attempt) = db.attempts.get_mut(&lease.attempt_id) {
                attempt["status"] = json!(outcome);
                attempt["outcome"] = json!(outcome);
                attempt["summary"] = json!(summary);
                attempt["finished_at"] = json!(now);
                attempt["stop_proof"] = proof_json.clone();
                attempt["cause"] = json!(event_cause);
                attempt["needs_reconcile"] = json!(outcome == "needs_reconcile");
                attempt["reconciled"] = json!(false);
            }
            record_event(
                &mut db,
                &lease.project_alias,
                task_uuid,
                outcome,
                json!({
                    "attempt_id": lease.attempt_id,
                    "revision": new_rev,
                    "summary": summary,
                    "stop_proof": proof_json,
                }),
                &Actor::new(ActorKind::Worker, &lease.worker_id),
                Some(event_cause),
                Some(summary),
                false,
            );
            Ok(())
        })();
        if result.is_err() {
            *db = snapshot;
        }
        result
    }

    fn cancellation_requested(&mut self, lease: &Lease) -> Result<bool, WorkerError> {
        let db = lock_db(&self.db);
        Self::verify_token(&db, lease)?;
        Ok(db
            .tasks
            .get(&lease.task_id)
            .map(|t| {
                t["cancel_requested"].as_bool() == Some(true)
                    || t["status"].as_str() == Some("cancelled")
            })
            .unwrap_or(false))
    }

    fn queue_review(
        &mut self,
        lease: &Lease,
        reconciliation_receipt_id: &str,
    ) -> Result<Option<String>, WorkerError> {
        let mut db = lock_db(&self.db);
        Self::verify_token(&db, lease)?;
        if let Some(task) = db.tasks.get_mut(&lease.task_id) {
            task["queued_review_receipt_id"] = json!(reconciliation_receipt_id);
        }
        Ok(None)
    }
}

impl ExecutionContextPort for SagaWorkerStore {
    fn read_plan(&mut self, lease: &Lease) -> Result<Option<Value>, WorkerError> {
        let db = lock_db(&self.db);
        Self::verify_token(&db, lease)?;
        let decision_id = lease
            .plan_decision_id
            .as_deref()
            .or(lease.scope_plan_decision_id.as_deref());
        let Some(id) = decision_id else {
            return Ok(None);
        };
        Ok(db.plan_decisions.get(id).cloned())
    }

    fn read_feedback(&mut self, lease: &Lease) -> Result<Option<Value>, WorkerError> {
        let db = lock_db(&self.db);
        Self::verify_token(&db, lease)?;
        Ok(None)
    }

    fn read_workflow_feedback(&mut self, lease: &Lease) -> Result<Option<Value>, WorkerError> {
        let db = lock_db(&self.db);
        Self::verify_token(&db, lease)?;
        Ok(None)
    }

    fn read_review_target(&mut self, lease: &Lease) -> Result<Option<Value>, WorkerError> {
        let db = lock_db(&self.db);
        Self::verify_token(&db, lease)?;
        Ok(None)
    }

    fn read_external_review_context(
        &mut self,
        lease: &Lease,
    ) -> Result<Option<Value>, WorkerError> {
        let db = lock_db(&self.db);
        Self::verify_token(&db, lease)?;
        Ok(None)
    }

    fn read_native_delivery_context(
        &mut self,
        lease: &Lease,
    ) -> Result<Option<NativeDeliveryContext>, WorkerError> {
        let db = lock_db(&self.db);
        Self::verify_token(&db, lease)?;
        Ok(None)
    }

    fn project_revisions(&mut self) -> Result<Vec<(String, String)>, WorkerError> {
        let db = lock_db(&self.db);
        let head = db
            .main_head
            .clone()
            .unwrap_or_else(|| "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_string());
        Ok(self
            .config
            .projects
            .iter()
            .map(|(alias, _)| (alias.clone(), head.clone()))
            .collect())
    }
}

impl ReconcilerPort for SagaWorkerStore {
    fn expire_leases(&mut self) -> Result<i32, WorkerError> {
        let mut db = lock_db(&self.db);
        let expired_ids: Vec<String> = db
            .attempts
            .iter()
            .filter(|(_, a)| {
                a["status"].as_str() == Some("running")
                    && a["lease_expired"].as_bool() == Some(true)
            })
            .map(|(id, _)| id.clone())
            .collect();
        let mut count = 0;
        for attempt_id in expired_ids {
            let now = db.now_iso();
            let attempt = db.attempts[&attempt_id].clone();
            let task_id_str = attempt["task_id"].as_str().unwrap_or("").to_string();
            let project_alias = attempt["project_alias"]
                .as_str()
                .unwrap_or("homelab")
                .to_string();
            let worker_id = attempt["worker_id"]
                .as_str()
                .unwrap_or("reconciler")
                .to_string();
            let Ok(task_uuid) = Uuid::parse_str(&task_id_str) else {
                continue;
            };
            let current_rev = db
                .tasks
                .get(&task_id_str)
                .and_then(|t| t["revision"].as_i64())
                .unwrap_or(1);
            let new_rev = current_rev + 1;
            if let Some(task) = db.tasks.get_mut(&task_id_str) {
                task["status"] = json!("needs_reconcile");
                task["revision"] = json!(new_rev);
                task["attempt_outcome"] = json!("needs_reconcile");
                task["outcome_summary"] = json!("Worker lease expired before attempt finished.");
                task["updated_at"] = json!(now);
            }
            if let Some(a) = db.attempts.get_mut(&attempt_id) {
                a["status"] = json!("needs_reconcile");
                a["outcome"] = json!("needs_reconcile");
                a["summary"] = json!("Worker lease expired before attempt finished.");
                a["finished_at"] = json!(now);
                a["needs_reconcile"] = json!(true);
                a["reconciled"] = json!(false);
                a["cause"] = json!("lease_lost");
            }
            record_event(
                &mut db,
                &project_alias,
                task_uuid,
                "needs_reconcile",
                json!({
                    "attempt_id": attempt_id,
                    "revision": new_rev,
                    "summary": "Worker lease expired before attempt finished.",
                }),
                &Actor::new(ActorKind::Worker, &worker_id),
                Some("lease_lost"),
                Some("Worker lease expired before attempt finished."),
                false,
            );
            count += 1;
        }
        Ok(count)
    }

    fn pending_reconciliations(&mut self, limit: i32) -> Result<Vec<RecoveryLease>, WorkerError> {
        let db = lock_db(&self.db);
        let mut out = Vec::new();
        for a in db.attempts.values() {
            if out.len() >= limit.max(0) as usize {
                break;
            }
            if a["needs_reconcile"].as_bool() != Some(true)
                || a["reconciled"].as_bool() == Some(true)
            {
                continue;
            }
            out.push(RecoveryLease {
                owner_id: self.config.owner.clone(),
                task_id: a["task_id"].as_str().unwrap_or("").to_string(),
                project_alias: a["project_alias"].as_str().unwrap_or("homelab").to_string(),
                base_revision: a["base_revision"]
                    .as_str()
                    .unwrap_or("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")
                    .to_string(),
                attempt_id: a["attempt_id"].as_str().unwrap_or("").to_string(),
                worker_id: a["worker_id"].as_str().unwrap_or("").to_string(),
                incarnation: a["incarnation"].as_str().unwrap_or("").to_string(),
                unit_name: a["unit_name"].as_str().unwrap_or("").to_string(),
            });
        }
        Ok(out)
    }

    fn reconcile(
        &mut self,
        lease: &RecoveryLease,
        workspace_digest: &str,
        stop_proof: &StopProof,
    ) -> Result<String, WorkerError> {
        if !stop_proof.scope_stopped {
            return Err(WorkerError::Protocol(
                "cannot reconcile attempt without verified stop proof".to_string(),
            ));
        }
        let mut db = lock_db(&self.db);
        let task_revision = db
            .tasks
            .get(&lease.task_id)
            .and_then(|t| t["revision"].as_i64())
            .ok_or_else(|| WorkerError::Protocol(format!("missing task {}", lease.task_id)))?;
        let receipt_id = Uuid::new_v4().to_string();
        let created_at = db.now_iso();
        db.receipts.insert(
            receipt_id.clone(),
            json!({
                "id": receipt_id,
                "receipt_id": receipt_id,
                "task_id": lease.task_id,
                "attempt_id": lease.attempt_id,
                "task_revision": task_revision,
                "workspace_digest": workspace_digest,
                "stop_proof": {
                    "unit_name": stop_proof.unit_name,
                    "scope_stopped": stop_proof.scope_stopped,
                    "source": stop_proof.source,
                    "checked_at": stop_proof.checked_at,
                },
                "created_at": created_at,
            }),
        );
        if let Some(attempt) = db.attempts.get_mut(&lease.attempt_id) {
            attempt["phase"] = json!("stopped");
            attempt["reservation_active"] = json!(false);
            attempt["reconciled"] = json!(true);
            attempt["needs_reconcile"] = json!(false);
            attempt["reconciliation_receipt_id"] = json!(receipt_id);
            attempt["workspace_digest"] = json!(workspace_digest);
        }
        if let Some(task) = db.tasks.get_mut(&lease.task_id) {
            task["reconciliation_receipt_id"] = json!(receipt_id);
            task["workspace_digest"] = json!(workspace_digest);
        }
        Ok(receipt_id)
    }

    fn post_merge_available(&mut self, _owner: &str) -> Result<bool, WorkerError> {
        Ok(true)
    }
}
