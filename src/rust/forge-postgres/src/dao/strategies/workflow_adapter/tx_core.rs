//! Core workflow scope, row locking, state reads, and event operations.

use serde_json::Value;
use tokio_postgres::types::ToSql;
use uuid::Uuid;

use forge_work::work_actors::Actor;
use forge_work::work_error::WorkError;

use crate::work_common::{actor_json, work_err, ADVISORY_LOCK_SALT};

use super::handle::WorkflowTxImpl;
use super::sql_binding::Params;
use super::transition;

pub(super) struct InsertEventParams<'a> {
    pub project: &'a str,
    pub task_id: Uuid,
    pub kind: &'a str,
    pub payload: Value,
    pub actor: &'a Actor,
    pub cause: Option<&'a str>,
    pub cause_detail: Option<&'a str>,
    pub first: bool,
}

impl<'x, 't, 'c, 'o> WorkflowTxImpl<'x, 't, 'c, 'o> {
    pub(super) fn tx_core_transition(
        &mut self,
        operation: forge_work::workflow_transition::WorkflowTransition<'_>,
    ) -> Result<Value, WorkError> {
        transition::execute(self, operation)
    }
    pub(super) fn tx_core_scope_id(&self) -> u64 {
        self.scope
    }
    pub(super) fn tx_core_owner(&self) -> &str {
        self.owner
    }
    pub(super) fn tx_core_project_lock(&mut self, project: &str) -> Result<(), WorkError> {
        let key = format!("{}\n{}", self.owner, project);
        let params: &[&(dyn ToSql + Sync)] = &[&key, &ADVISORY_LOCK_SALT];
        self.tx
            .call_void(
                "SELECT pg_advisory_xact_lock(hashtextextended($1::text,$2::bigint))",
                params,
            )
            .map_err(work_err)
    }
    pub(super) fn tx_core_savepoint(&mut self, name: &str) -> Result<(), WorkError> {
        self.tx
            .call_void(&format!("SAVEPOINT {name}"), &[])
            .map_err(work_err)
    }
    pub(super) fn tx_core_rollback_to_savepoint(&mut self, name: &str) -> Result<(), WorkError> {
        self.tx
            .call_void(&format!("ROLLBACK TO SAVEPOINT {name}"), &[])
            .map_err(work_err)
    }
    pub(super) fn tx_core_release_savepoint(&mut self, name: &str) -> Result<(), WorkError> {
        self.tx
            .call_void(&format!("RELEASE SAVEPOINT {name}"), &[])
            .map_err(work_err)
    }
    pub(super) fn tx_core_notify_jobs(&mut self) -> Result<(), WorkError> {
        self.tx
            .call_void("SELECT pg_notify('forge_coding_jobs','')", &[])
            .map_err(work_err)
    }
    pub(super) fn tx_core_insert_event(
        &mut self,
        params: InsertEventParams<'_>,
    ) -> Result<(), WorkError> {
        let mut merged = params.payload;
        if let Some(object) = merged.as_object_mut() {
            object.insert("actor".to_string(), actor_json(params.actor));
            if let Some(cause) = params.cause {
                object.insert("cause".to_string(), Value::String(cause.to_string()));
                if let Some(detail) = params.cause_detail {
                    object.insert(
                        "cause_detail".to_string(),
                        Value::String(detail.to_string()),
                    );
                }
            }
        }
        crate::work_rows::insert_event_raw(
            self.tx,
            self.owner,
            params.project,
            params.task_id,
            params.kind,
            merged,
            params.first,
        )
    }
    pub(super) fn tx_core_workflow(
        &mut self,
        workflow_id: Uuid,
        for_update: bool,
    ) -> Result<Option<Value>, WorkError> {
        let lock = if for_update { " FOR UPDATE" } else { "" };
        let sql = format!(
            "SELECT to_jsonb(t) FROM (SELECT * FROM forge_agent.coding_workflows WHERE workflow_id=$1{lock}) t"
        );
        self.one(
            &sql,
            &vec![Box::new(workflow_id) as Box<dyn ToSql + Sync + Send>],
        )
    }
    pub(super) fn tx_core_task(
        &mut self,
        task_id: Uuid,
        for_update: bool,
    ) -> Result<Option<Value>, WorkError> {
        let lock = if for_update { " FOR UPDATE" } else { "" };
        let sql = format!(
            "SELECT to_jsonb(t) FROM (SELECT * FROM forge_agent.coding_tasks WHERE owner_id=$1 AND id=$2{lock}) t"
        );
        let params: Params = vec![Box::new(self.owner.to_string()), Box::new(task_id)];
        self.one(&sql, &params)
    }
    pub(super) fn tx_core_task_in_project(
        &mut self,
        project: &str,
        task_id: Uuid,
        for_update: bool,
    ) -> Result<Option<Value>, WorkError> {
        let lock = if for_update { " FOR UPDATE" } else { "" };
        let sql = format!(
            "SELECT to_jsonb(t) FROM (SELECT * FROM forge_agent.coding_tasks WHERE owner_id=$1 AND project_alias=$2 AND id=$3{lock}) t"
        );
        let params: Params = vec![
            Box::new(self.owner.to_string()),
            Box::new(project.to_string()),
            Box::new(task_id),
        ];
        self.one(&sql, &params)
    }
    pub(super) fn tx_core_tasks_of_workflow(
        &mut self,
        workflow_id: Uuid,
    ) -> Result<Vec<Value>, WorkError> {
        let params: Params = vec![Box::new(self.owner.to_string()), Box::new(workflow_id)];
        self.many(
            "SELECT to_jsonb(t) FROM (SELECT * FROM forge_agent.coding_tasks WHERE owner_id=$1 AND workflow_id=$2 ORDER BY created_at) t",
            &params,
        )
    }
    pub(super) fn tx_core_lock_workflow_tasks(
        &mut self,
        workflow_id: Uuid,
    ) -> Result<(), WorkError> {
        self.tx
            .query_rows(
                "SELECT id FROM forge_agent.coding_tasks WHERE workflow_id=$1 ORDER BY id FOR UPDATE",
                &[&workflow_id],
            )
            .map_err(work_err)?;
        Ok(())
    }
    pub(super) fn tx_core_workflow_review(
        &mut self,
        workflow_review_id: Uuid,
        for_update: bool,
    ) -> Result<Option<Value>, WorkError> {
        let lock = if for_update { " FOR UPDATE" } else { "" };
        let sql = format!(
            "SELECT to_jsonb(t) FROM (SELECT * FROM forge_agent.coding_workflow_reviews WHERE workflow_review_id=$1{lock}) t"
        );
        let params: Params = vec![Box::new(workflow_review_id)];
        self.one(&sql, &params)
    }
    pub(super) fn tx_core_action(
        &mut self,
        action_id: Uuid,
        for_update: bool,
    ) -> Result<Option<Value>, WorkError> {
        let lock = if for_update { " FOR UPDATE" } else { "" };
        let sql = format!(
            "SELECT to_jsonb(t) FROM (SELECT * FROM forge_agent.coding_workflow_actions WHERE action_id=$1{lock}) t"
        );
        let params: Params = vec![Box::new(action_id)];
        self.one(&sql, &params)
    }
    pub(super) fn tx_core_action_by_source(
        &mut self,
        workflow_id: Uuid,
        kind: &str,
        source_key: &str,
    ) -> Result<Option<Value>, WorkError> {
        let params: Params = vec![
            Box::new(workflow_id),
            Box::new(kind.to_string()),
            Box::new(source_key.to_string()),
        ];
        self.one(
            "SELECT to_jsonb(t) FROM (SELECT * FROM forge_agent.coding_workflow_actions WHERE workflow_id=$1 AND kind=$2 AND source_key=$3) t",
            &params,
        )
    }
    pub(super) fn tx_core_actions_by_source_prefix(
        &mut self,
        workflow_id: Uuid,
        kind: Option<&str>,
        prefix: &str,
    ) -> Result<Vec<Value>, WorkError> {
        let pattern = format!("{prefix}%");
        let params: Params = vec![
            Box::new(workflow_id),
            Box::new(pattern),
            Box::new(kind.map(str::to_string)),
        ];
        self.many(
            "SELECT to_jsonb(t) FROM (SELECT * FROM forge_agent.coding_workflow_actions WHERE workflow_id=$1 AND source_key LIKE $2 AND ($3::text IS NULL OR kind=$3)) t",
            &params,
        )
    }
    pub(super) fn tx_core_count_actions_by_source_prefix(
        &mut self,
        workflow_id: Uuid,
        kind: Option<&str>,
        prefix: &str,
    ) -> Result<i64, WorkError> {
        let pattern = format!("{prefix}%");
        let params: &[&(dyn ToSql + Sync)] = &[&workflow_id, &pattern, &kind];
        self.tx
            .call_scalar(
                "SELECT count(*) FROM forge_agent.coding_workflow_actions WHERE workflow_id=$1 AND source_key LIKE $2 AND ($3::text IS NULL OR kind=$3)",
                params,
            )
            .map_err(work_err)
            .map(|value: Option<i64>| value.unwrap_or(0))
    }
    pub(super) fn tx_core_attempt(
        &mut self,
        task_id: Uuid,
        attempt_id: Uuid,
    ) -> Result<Option<Value>, WorkError> {
        let params: Params = vec![
            Box::new(self.owner.to_string()),
            Box::new(task_id),
            Box::new(attempt_id),
        ];
        self.one(
            "SELECT to_jsonb(t) FROM (SELECT * FROM forge_agent.coding_attempts WHERE owner_id=$1 AND task_id=$2 AND attempt_id=$3) t",
            &params,
        )
    }
    pub(super) fn tx_core_attempts_of_task(
        &mut self,
        task_id: Uuid,
    ) -> Result<Vec<Value>, WorkError> {
        let params: Params = vec![Box::new(task_id)];
        self.many(
            "SELECT to_jsonb(t) FROM (SELECT * FROM forge_agent.coding_attempts WHERE task_id=$1 ORDER BY attempt_no) t",
            &params,
        )
    }
    pub(super) fn tx_core_receipt_by_id(
        &mut self,
        task_id: Uuid,
        receipt_id: Uuid,
    ) -> Result<Option<Value>, WorkError> {
        let params: Params = vec![
            Box::new(self.owner.to_string()),
            Box::new(task_id),
            Box::new(receipt_id),
        ];
        self.one(
            "SELECT to_jsonb(t) FROM (SELECT * FROM forge_agent.coding_reconciliation_receipts WHERE owner_id=$1 AND task_id=$2 AND receipt_id=$3) t",
            &params,
        )
    }
    pub(super) fn tx_core_receipt_for_attempt(
        &mut self,
        task_id: Uuid,
        attempt_id: Uuid,
        task_revision: i64,
    ) -> Result<Option<Value>, WorkError> {
        let params: Params = vec![
            Box::new(self.owner.to_string()),
            Box::new(task_id),
            Box::new(attempt_id),
            Box::new(task_revision),
        ];
        self.one(
            "SELECT to_jsonb(t) FROM (SELECT * FROM forge_agent.coding_reconciliation_receipts WHERE owner_id=$1 AND task_id=$2 AND attempt_id=$3 AND task_revision=$4) t",
            &params,
        )
    }
    pub(super) fn tx_core_review_row(
        &mut self,
        review_id: Uuid,
        for_update: bool,
    ) -> Result<Option<Value>, WorkError> {
        let lock = if for_update { " FOR UPDATE" } else { "" };
        let sql = format!(
            "SELECT to_jsonb(t) FROM (SELECT * FROM forge_agent.coding_reviews WHERE review_id=$1{lock}) t"
        );
        let params: Params = vec![Box::new(review_id)];
        self.one(&sql, &params)
    }
    pub(super) fn tx_core_latest_local_review(
        &mut self,
        project: &str,
        task_id: Uuid,
        attempt_id: Uuid,
    ) -> Result<Option<Value>, WorkError> {
        let params: Params = vec![
            Box::new(self.owner.to_string()),
            Box::new(project.to_string()),
            Box::new(task_id),
            Box::new(attempt_id),
        ];
        self.one(
            "SELECT to_jsonb(t) FROM (SELECT * FROM forge_agent.coding_reviews WHERE owner_id=$1 AND project_alias=$2 AND task_id=$3 AND attempt_id=$4 AND phase='local' ORDER BY created_at DESC LIMIT 1) t",
            &params,
        )
    }
    pub(super) fn tx_core_plan_decision(
        &mut self,
        decision_id: Uuid,
    ) -> Result<Option<Value>, WorkError> {
        let params: Params = vec![Box::new(self.owner.to_string()), Box::new(decision_id)];
        self.one(
            "SELECT to_jsonb(t) FROM (SELECT * FROM forge_agent.coding_plan_decisions WHERE owner_id=$1 AND decision_id=$2) t",
            &params,
        )
    }
    pub(super) fn tx_core_budget(
        &mut self,
        project: &str,
        root_task_id: Uuid,
    ) -> Result<Option<Value>, WorkError> {
        let params: Params = vec![
            Box::new(self.owner.to_string()),
            Box::new(project.to_string()),
            Box::new(root_task_id),
        ];
        self.one(
            "SELECT to_jsonb(t) FROM (SELECT * FROM forge_agent.coding_review_budget WHERE owner_id=$1 AND project_alias=$2 AND root_task_id=$3) t",
            &params,
        )
    }
    pub(super) fn tx_core_readiness(
        &mut self,
        policy_digests: Option<&[String]>,
    ) -> Result<Vec<Value>, WorkError> {
        let digests: Option<Vec<String>> = policy_digests.map(|values| values.to_vec());
        let params: Params = vec![Box::new(self.owner.to_string()), Box::new(digests)];
        self.many(
            "SELECT to_jsonb(t) FROM (SELECT policy_digest,projects,profiles FROM forge_agent.coding_worker_readiness WHERE owner_id=$1 AND observed_at>=clock_timestamp()-interval '90 seconds' AND ($2::text[] IS NULL OR policy_digest=ANY($2))) t",
            &params,
        )
    }
    pub(super) fn tx_core_role_granted(
        &mut self,
        workflow_id: Uuid,
        profile: &str,
        mode: &str,
    ) -> Result<bool, WorkError> {
        let params: &[&(dyn ToSql + Sync)] = &[&workflow_id, &profile, &mode];
        self.tx
            .call_bool(
                "SELECT forge_agent.coding_workflow_role_granted($1,$2,$3) AS allowed",
                params,
            )
            .map_err(work_err)
    }
    pub(super) fn tx_core_policy_drifted(
        &mut self,
        workflow_id: Uuid,
        current_snapshot: &Value,
    ) -> Result<Option<bool>, WorkError> {
        let ready: bool = self
            .tx
            .call_bool(
                "SELECT to_regprocedure('forge_agent.coding_identity_register(text,text,text,text,jsonb,text)') IS NOT NULL AS ready",
                &[],
            )
            .map_err(work_err)?;
        if !ready {
            return Ok(None);
        }
        let params: Params = vec![Box::new(self.owner.to_string()), Box::new(workflow_id)];
        let document = self.one(
            "SELECT c.document FROM forge_agent.coding_task_identities i JOIN forge_agent.coding_identity_catalog c ON c.identity_id=i.workflow_policy_id WHERE i.owner_id=$1 AND i.workflow_id=$2 ORDER BY i.created_at LIMIT 1",
            &params,
        )?;
        let Some(document) = document else {
            return Ok(None);
        };
        let mut current = current_snapshot.clone();
        if let Some(object) = current.as_object_mut() {
            object.remove("policy_digest");
        }
        Ok(Some(document != current))
    }
    pub(super) fn tx_core_artifact(
        &mut self,
        task_id: Uuid,
        attempt_id: Uuid,
    ) -> Result<Value, WorkError> {
        let params: Params = vec![
            Box::new(self.owner.to_string()),
            Box::new(task_id),
            Box::new(attempt_id),
        ];
        let row = self.one(
            "SELECT to_jsonb(t) FROM (SELECT a.result_sha256,a.result_byte_count,a.phase,a.reservation_active,a.lease_expires_at,string_agg(c.content,'' ORDER BY c.chunk_index) AS content FROM forge_agent.coding_attempts a JOIN forge_agent.coding_result_chunks c ON(c.owner_id,c.project_alias,c.task_id,c.attempt_id)=(a.owner_id,a.project_alias,a.task_id,a.attempt_id) WHERE a.owner_id=$1 AND a.task_id=$2 AND a.attempt_id=$3 GROUP BY a.owner_id,a.project_alias,a.task_id,a.attempt_id) t",
            &params,
        )?;
        let mismatch = || WorkError::rejected(409, "result_mismatch");
        let row = row.ok_or_else(mismatch)?;
        let content = row["content"].as_str().ok_or_else(mismatch)?;
        if row["phase"].as_str() != Some("stopped")
            || row["reservation_active"].as_bool() != Some(false)
            || !row["lease_expires_at"].is_null()
            || content.len() as i64 != row["result_byte_count"].as_i64().unwrap_or(-1)
            || forge_work::canonical::sha256_hex(content.as_bytes())
                != row["result_sha256"].as_str().unwrap_or_default()
        {
            return Err(mismatch());
        }
        Ok(row)
    }
    pub(super) fn tx_core_owner_continuation_used(
        &mut self,
        workflow_id: Uuid,
    ) -> Result<bool, WorkError> {
        let key = format!("owner-code-resume:{workflow_id}");
        let params: &[&(dyn ToSql + Sync)] = &[&workflow_id, &key];
        self.tx
            .call_bool(
                "SELECT EXISTS(SELECT 1 FROM forge_agent.coding_workflow_actions WHERE workflow_id=$1 AND kind='decide' AND source_key=$2 AND status='completed') AS used",
                params,
            )
            .map_err(work_err)
    }
    pub(super) fn tx_core_revival_floor(
        &mut self,
        workflow_id: Uuid,
    ) -> Result<Option<String>, WorkError> {
        let params: &[&(dyn ToSql + Sync)] = &[&workflow_id];
        self.tx
            .call_text(
                "SELECT max(created_at)::text FROM forge_agent.coding_workflow_actions WHERE workflow_id=$1 AND kind='decide' AND status='completed' AND source_key LIKE 'native-revival:%'",
                params,
            )
            .map_err(work_err)
    }
    pub(super) fn tx_core_retained_sources(
        &mut self,
        workflow_id: Uuid,
    ) -> Result<Vec<Value>, WorkError> {
        let params: Params = vec![Box::new(workflow_id)];
        let rows = self.many(
            "SELECT finish_receipt FROM forge_agent.coding_workflow_actions WHERE workflow_id=$1 AND kind='decide' AND status='completed' AND source_key LIKE 'policy-continuation:%'",
            &params,
        )?;
        let mut bindings = Vec::new();
        for row in rows {
            if let Some(sources) = row["finish_receipt"]["receipt"]["retained_sources"].as_array() {
                bindings.extend(sources.iter().cloned());
            }
        }
        Ok(bindings)
    }
    pub(super) fn tx_core_queue_count(&mut self, project: &str) -> Result<i64, WorkError> {
        let params: &[&(dyn ToSql + Sync)] = &[&self.owner, &project];
        self.tx
            .call_scalar(
                "SELECT count(*) FROM forge_agent.coding_tasks WHERE owner_id=$1 AND project_alias=$2 AND status IN('queued','running','cancel_requested')",
                params,
            )
            .map_err(work_err)
            .map(|value: Option<i64>| value.unwrap_or(0))
    }
    pub(super) fn tx_core_max_review_no(
        &mut self,
        project: &str,
        task_id: Uuid,
    ) -> Result<Option<i64>, WorkError> {
        let params: &[&(dyn ToSql + Sync)] = &[&self.owner, &project, &task_id];
        self.tx
            .call_scalar::<i32>(
                "SELECT max(review_no) FROM forge_agent.coding_reviews WHERE owner_id=$1 AND project_alias=$2 AND task_id=$3",
                params,
            )
            .map(|value| value.map(i64::from))
            .map_err(work_err)
    }
    // -- process / authority / revival probes ----------------------

    pub(super) fn tx_core_review_identity(
        &mut self,
        workflow_review_id: Uuid,
    ) -> Result<Option<(Uuid, Uuid)>, WorkError> {
        let params: &[&(dyn ToSql + Sync)] = &[&workflow_review_id];
        let rows = self
            .tx
            .query_rows(
                "SELECT r.source_task_id,w.root_task_id FROM forge_agent.coding_workflow_reviews r JOIN forge_agent.coding_workflows w USING(workflow_id) WHERE r.workflow_review_id=$1",
                params,
            )
            .map_err(work_err)?;
        Ok(rows
            .first()
            .map(|row| (row.get::<usize, Uuid>(0), row.get::<usize, Uuid>(1))))
    }
    pub(super) fn tx_core_lock_task(&mut self, task_id: Uuid) -> Result<(), WorkError> {
        self.tx
            .query_rows(
                "SELECT id FROM forge_agent.coding_tasks WHERE owner_id=$1 AND id=$2 FOR UPDATE",
                &[&self.owner, &task_id],
            )
            .map_err(work_err)?;
        Ok(())
    }
    pub(super) fn tx_core_lease_valid(&mut self, action_id: Uuid) -> Result<bool, WorkError> {
        let params: &[&(dyn ToSql + Sync)] = &[&action_id];
        self.tx
            .call_bool(
                "SELECT lease_expires_at>clock_timestamp() AS valid FROM forge_agent.coding_workflow_actions WHERE action_id=$1",
                params,
            )
            .map_err(work_err)
    }
    pub(super) fn tx_core_action_lease_state(
        &mut self,
        action_id: Uuid,
    ) -> Result<Option<(String, Option<String>, bool)>, WorkError> {
        let params: &[&(dyn ToSql + Sync)] = &[&action_id];
        let rows = self
            .tx
            .query_rows(
                "SELECT status,lease_token,lease_expires_at>clock_timestamp() AS valid FROM forge_agent.coding_workflow_actions WHERE action_id=$1 FOR UPDATE",
                params,
            )
            .map_err(work_err)?;
        Ok(rows.first().map(|row| {
            (
                row.get::<usize, String>(0),
                row.get::<usize, Option<Uuid>>(1)
                    .map(|token| token.to_string()),
                row.get::<usize, Option<bool>>(2).unwrap_or(false),
            )
        }))
    }
    pub(super) fn tx_core_workflow_state(
        &mut self,
        workflow_id: Uuid,
    ) -> Result<Option<(bool, String)>, WorkError> {
        let params: &[&(dyn ToSql + Sync)] = &[&workflow_id];
        let rows = self
            .tx
            .query_rows(
                "SELECT enabled,phase FROM forge_agent.coding_workflows WHERE workflow_id=$1",
                params,
            )
            .map_err(work_err)?;
        Ok(rows
            .first()
            .map(|row| (row.get::<usize, bool>(0), row.get::<usize, String>(1))))
    }
    pub(super) fn tx_core_revival_live(&mut self, workflow_id: Uuid) -> Result<bool, WorkError> {
        let params: &[&(dyn ToSql + Sync)] = &[&workflow_id];
        self.tx
            .call_bool(
                "SELECT EXISTS(SELECT 1 FROM forge_agent.coding_attempts a JOIN forge_agent.coding_tasks t ON(t.owner_id,t.project_alias,t.id)=(a.owner_id,a.project_alias,a.task_id) WHERE t.workflow_id=$1 AND(a.reservation_active OR a.lease_expires_at IS NOT NULL)) OR EXISTS(SELECT 1 FROM forge_agent.coding_tasks WHERE workflow_id=$1 AND status IN('queued','running','cancel_requested')) OR EXISTS(SELECT 1 FROM forge_agent.coding_workflow_actions WHERE workflow_id=$1 AND status IN('pending','leased')) AS live",
                params,
            )
            .map_err(work_err)
    }
    pub(super) fn tx_core_operator_cancelled(
        &mut self,
        workflow_id: Uuid,
    ) -> Result<bool, WorkError> {
        let params: &[&(dyn ToSql + Sync)] = &[&workflow_id];
        self.tx
            .call_bool(
                "SELECT EXISTS(SELECT 1 FROM forge_agent.coding_events e JOIN forge_agent.coding_tasks t ON(t.owner_id,t.project_alias,t.id)=(e.owner_id,e.project_alias,e.task_id) WHERE t.workflow_id=$1 AND e.event_kind IN('cancelled','cancel_requested') AND(e.payload->>'cause'='operator_request' OR e.payload->'actor'->>'kind'='operator')) AS by_person",
                params,
            )
            .map_err(work_err)
    }
}
