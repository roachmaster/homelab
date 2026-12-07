use super::*;

impl MergeStorePort for SagaDeliveryStore {
    fn merge_claim(&self, worker_id: &str) -> Result<Option<Value>, ProviderError> {
        let mut db = self.db.lock().unwrap_or_else(|p| p.into_inner());
        let candidate_id = db
            .actions
            .iter()
            .find(|(_, row)| {
                row["kind"].as_str() == Some("merge")
                    && row["status"].as_str() == Some("pending")
                    && db
                        .workflows
                        .get(row["workflow_id"].as_str().unwrap_or(""))
                        .and_then(|wf| wf["enabled"].as_bool())
                        != Some(false)
            })
            .map(|(id, _)| id.clone());
        let Some(id) = candidate_id else {
            return Ok(None);
        };
        let lease_token = Uuid::new_v4().to_string();
        let row = db.actions.get_mut(&id).expect("merge action present");
        row["status"] = json!("leased");
        row["leased_by"] = json!(worker_id);
        row["lease_token"] = json!(lease_token);
        row["lease_expires_at"] = json!("2026-11-27T04:00:00+00:00");
        Ok(Some(row.clone()))
    }

    fn merge_renew(&self, job: &Value) -> Result<bool, ProviderError> {
        let db = self.db.lock().unwrap_or_else(|p| p.into_inner());
        let id = job["merge_id"].as_str().unwrap_or("");
        Ok(db
            .actions
            .get(id)
            .map(|row| {
                row["status"].as_str() == Some("leased") && row["lease_token"] == job["lease_token"]
            })
            .unwrap_or(false))
    }

    fn merge_intent(&self, job: &Value, intent: &Value) -> Result<Value, ProviderError> {
        let mut db = self.db.lock().unwrap_or_else(|p| p.into_inner());
        let id = job["merge_id"].as_str().unwrap_or("");
        let row = db
            .actions
            .get_mut(id)
            .ok_or_else(|| ProviderError::Other("unknown merge action".to_string()))?;
        row["intent"] = intent.clone();
        Ok(intent.clone())
    }

    fn merge_observed_base(&self, job: &Value, observed: &str) -> Result<bool, ProviderError> {
        let mut db = self.db.lock().unwrap();
        let row = db
            .actions
            .get_mut(job["merge_id"].as_str().unwrap())
            .unwrap();
        if row["status"] != "leased"
            || row["lease_token"] != job["lease_token"]
            || row["intent"]["expected_main"].as_str() != Some(observed)
        {
            return Ok(false);
        }
        row["observed_base"] = json!(observed);
        row["status"] = json!("pending");
        Ok(true)
    }

    fn merge_finish(
        &self,
        job: &Value,
        status: &str,
        receipt: &Value,
    ) -> Result<Value, ProviderError> {
        let mut db = self.db.lock().unwrap_or_else(|p| p.into_inner());
        let action_id = job["merge_id"].as_str().unwrap_or("").to_string();
        let wf_id = job["workflow_id"].as_str().unwrap_or("").to_string();
        let task_id_str = job["task_id"].as_str().unwrap_or("").to_string();
        let project = job["project_alias"]
            .as_str()
            .unwrap_or("homelab")
            .to_string();
        let stored_status = if status == "merged" {
            "completed"
        } else {
            status
        };
        let finish_receipt = json!({
            "status": status,
            "receipt": receipt,
        });
        if let Some(row) = db.actions.get_mut(&action_id) {
            row["status"] = json!(stored_status);
            row["finish_token"] = job["lease_token"].clone();
            row["finish_receipt"] = finish_receipt.clone();
            row["lease_token"] = Value::Null;
            row["lease_expires_at"] = Value::Null;
        }
        let summary = receipt["summary"].as_str().unwrap_or("").to_string();
        let coordinator_actor = Actor::new(ActorKind::Coordinator, "coordinator-1");
        if status == "merged" {
            if let Some(wf) = db.workflows.get_mut(&wf_id) {
                wf["phase"] = json!("completed");
                wf["escalation_reason"] = json!("");
            }
            let task_keys: Vec<String> = db
                .tasks
                .values()
                .filter(|task| {
                    task["workflow_id"].as_str() == Some(&wf_id)
                        && task["workflow_review_id"].is_null()
                        && task["status"].as_str() == Some("awaiting_review")
                })
                .map(|task| task["id"].as_str().unwrap_or("").to_string())
                .collect();
            for key in task_keys {
                if let Some(task) = db.tasks.get_mut(&key) {
                    task["status"] = json!("completed");
                    let rev = task["revision"].as_i64().unwrap_or(1) + 1;
                    task["revision"] = json!(rev);
                }
            }
            if let Ok(task_uuid) = Uuid::parse_str(&task_id_str) {
                record_event(
                    &mut db,
                    &project,
                    task_uuid,
                    "checkpoint",
                    json!({
                        "status": "merged",
                        "merge_id": action_id,
                        "merge_commit": receipt["merge_commit"],
                        "candidate_commit": receipt["candidate_commit"],
                    }),
                    &Actor::new(ActorKind::Service, "forge-merge-worker"),
                    None,
                    None,
                    false,
                );
            }
        } else {
            let cause = if summary.contains("budget") {
                "budget_exhausted".to_string()
            } else {
                escalation_cause(&summary, None).unwrap_or_else(|_| "handoff".to_string())
            };
            let root_id_str = db
                .workflows
                .get(&wf_id)
                .and_then(|wf| wf["root_task_id"].as_str())
                .unwrap_or(&task_id_str)
                .to_string();
            if let Some(wf) = db.workflows.get_mut(&wf_id) {
                wf["enabled"] = json!(false);
                wf["phase"] = json!("escalated");
                wf["escalation_reason"] = json!(summary);
                wf["escalation_cause"] = json!(cause);
            }
            if let Ok(task_uuid) = Uuid::parse_str(&task_id_str) {
                record_event(
                    &mut db,
                    &project,
                    task_uuid,
                    "checkpoint",
                    json!({
                        "status": status,
                        "merge_id": action_id,
                        "summary": receipt["summary"],
                        "escalation_cause": cause,
                    }),
                    &Actor::new(ActorKind::Service, "forge-merge-worker"),
                    None,
                    None,
                    false,
                );
            }
            if let Ok(root_uuid) = Uuid::parse_str(&root_id_str) {
                record_event(
                    &mut db,
                    &project,
                    root_uuid,
                    "escalated",
                    json!({
                        "workflow_id": wf_id,
                        "phase": "escalated",
                        "escalation_reason": receipt["summary"],
                        "escalation_cause": cause,
                    }),
                    &coordinator_actor,
                    None,
                    None,
                    false,
                );
            }
        }
        Ok(finish_receipt)
    }

    fn native_merge_failure(
        &self,
        job: &Value,
        outcome: &Value,
    ) -> Result<Value, NativeMergeFailureError> {
        {
            let mut budget = self.state.lock().unwrap_or_else(|p| p.into_inner());
            if budget.repair_attempts >= budget.repair_budget {
                return Err(NativeMergeFailureError::Conflict);
            }
            budget.repair_attempts += 1;
        }
        let mut db = self.db.lock().unwrap_or_else(|p| p.into_inner());
        let action_id = job["merge_id"].as_str().unwrap_or("").to_string();
        let wf_id = job["workflow_id"].as_str().unwrap_or("").to_string();
        let task_id_str = job["task_id"].as_str().unwrap_or("").to_string();
        let project = job["project_alias"]
            .as_str()
            .unwrap_or("homelab")
            .to_string();

        let source_task = db
            .tasks
            .get(&task_id_str)
            .cloned()
            .ok_or_else(|| NativeMergeFailureError::Other("missing source task".to_string()))?;
        let wf = db
            .workflows
            .get(&wf_id)
            .cloned()
            .ok_or_else(|| NativeMergeFailureError::Other("missing workflow".to_string()))?;
        let root_task_id = wf["root_task_id"]
            .as_str()
            .unwrap_or(&task_id_str)
            .to_string();
        let correlation_id = source_task["correlation_id"].clone();
        let child_task_id = Uuid::new_v4();
        let source_review_id = outcome["source_review_id"]
            .as_str()
            .map(str::to_string)
            .unwrap_or_else(|| Uuid::new_v4().to_string());
        let feedback_id = Uuid::new_v4().to_string();

        let receipt = json!({
            "policy": "forge-native-delivery-repair-v1",
            "status": "repair",
            "merge_id": action_id,
            "workflow_id": wf_id,
            "source_review_id": source_review_id,
            "feedback_id": feedback_id,
            "repair_task_id": child_task_id.to_string(),
            "failure": outcome,
        });

        if let Some(action) = db.actions.get_mut(&action_id) {
            action["status"] = json!("handoff");
            action["finish_token"] = job["lease_token"].clone();
            action["finish_receipt"] = receipt.clone();
            action["lease_token"] = Value::Null;
            action["lease_expires_at"] = Value::Null;
        }
        if let Some(wf_row) = db.workflows.get_mut(&wf_id) {
            wf_row["phase"] = json!("repair");
        }
        if let Ok(src_uuid) = Uuid::parse_str(&task_id_str) {
            record_event(
                &mut db,
                &project,
                src_uuid,
                "checkpoint",
                receipt.clone(),
                &Actor::new(ActorKind::Service, "forge-coding-reconciler"),
                None,
                None,
                false,
            );
        }

        let created_at = db.now_iso();
        db.tasks.insert(
            child_task_id.to_string(),
            json!({
                "id": child_task_id.to_string(),
                "workflow_id": wf_id,
                "project_alias": project,
                "parent_task_id": task_id_str,
                "repair_root_task_id": root_task_id,
                "plan_decision_id": source_task["plan_decision_id"],
                "scope_plan_decision_id": source_task["scope_plan_decision_id"],
                "workflow_review_id": Value::Null,
                "mode": "implement",
                "status": "queued",
                "revision": 1,
                "correlation_id": correlation_id,
                "base_revision": outcome["integration_base"],
                "feedback_id": feedback_id,
                "created_at": created_at,
            }),
        );
        record_event(
            &mut db,
            &project,
            child_task_id,
            "queued",
            json!({
                "mode": "implement",
                "repair_for_task_id": task_id_str,
                "source_review_id": source_review_id,
                "feedback_id": feedback_id,
                "correlation_id": correlation_id,
            }),
            &Actor::new(ActorKind::Service, "forge-coding-reconciler"),
            None,
            None,
            true,
        );

        Ok(receipt)
    }
}

impl PublicationClaimPort for SagaDeliveryStore {
    fn publication_claim(&self, _worker_id: &str) -> Result<Option<Value>, ProviderError> {
        Ok(None)
    }
    fn publication_claim_for_branch_policy(
        &self,
        _worker_id: &str,
    ) -> Result<Option<Value>, ProviderError> {
        Ok(None)
    }
    fn review_claim(&self, worker_id: &str) -> Result<Option<Value>, ProviderError> {
        let mut db = self.db.lock().unwrap_or_else(|p| p.into_inner());
        let review_key = db
            .reviews
            .iter()
            .find(|(_, row)| row["status"].as_str() == Some("pending"))
            .map(|(id, _)| id.clone());
        let Some(id) = review_key else {
            return Ok(None);
        };
        let lease_token = Uuid::new_v4().to_string();
        let row = db.reviews.get_mut(&id).expect("review present");
        row["status"] = json!("checking");
        row["leased_by"] = json!(worker_id);
        row["lease_token"] = json!(lease_token);
        Ok(Some(row.clone()))
    }
    fn review_claim_for_branch_policy(
        &self,
        worker_id: &str,
    ) -> Result<Option<Value>, ProviderError> {
        self.review_claim(worker_id)
    }
    fn merge_claim(&self, worker_id: &str) -> Result<Option<Value>, ProviderError> {
        MergeStorePort::merge_claim(self, worker_id)
    }
    fn publication_renew(&self, _job: &Value) -> Result<bool, ProviderError> {
        Ok(true)
    }
    fn publication_finish(
        &self,
        _job: &Value,
        status: &str,
        _summary: &str,
        _branch: Option<&str>,
        _commit_sha: Option<&str>,
        _pr_url: Option<&str>,
    ) -> Result<Value, ProviderError> {
        Ok(json!({"status": status}))
    }
}

impl ReviewStorePort for SagaDeliveryStore {
    fn review_renew(&self, job: &Value) -> Result<bool, StoreFailure> {
        let db = self.db.lock().unwrap_or_else(|p| p.into_inner());
        let id = job["review_id"].as_str().unwrap_or("");
        Ok(db
            .reviews
            .get(id)
            .map(|row| {
                row["status"].as_str() == Some("checking")
                    && row["lease_token"] == job["lease_token"]
            })
            .unwrap_or(false))
    }

    fn review_finish(&self, job: &Value, outcome: &Value) -> Result<Value, StoreFailure> {
        let mut db = self.db.lock().unwrap_or_else(|p| p.into_inner());
        let review_id = job["review_id"].as_str().unwrap_or("").to_string();
        let task_id_str = job["task_id"].as_str().unwrap_or("").to_string();
        let project = job["project_alias"]
            .as_str()
            .unwrap_or("homelab")
            .to_string();
        let disposition = outcome["disposition"].as_str().unwrap_or("handoff");
        if let Some(row) = db.reviews.get_mut(&review_id) {
            row["status"] = json!(disposition);
            row["reason"] = outcome["reason"].clone();
            row["verification"] = outcome["verification"].clone();
            row["finish_token"] = job["lease_token"].clone();
            row["finish_receipt"] = outcome.clone();
        }
        if let Ok(task_uuid) = Uuid::parse_str(&task_id_str) {
            record_event(
                &mut db,
                &project,
                task_uuid,
                "checkpoint",
                json!({
                    "review_id": review_id,
                    "status": disposition,
                    "reason": outcome["reason"],
                }),
                &Actor::new(ActorKind::Service, "forge-review-worker"),
                None,
                None,
                false,
            );
        }
        Ok(outcome.clone())
    }
}
