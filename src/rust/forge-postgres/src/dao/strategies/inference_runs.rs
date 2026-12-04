//! Binds standalone inference statements to one scoped transaction.

use crate::dao::WorkflowTransactions;
use crate::io_client::{DatabaseRow, TransactionClient, TransactionMode};
use crate::tx::Tx;
use crate::work_common::{col, work_err};
use forge_work::WorkError;
use serde_json::Value;
use std::sync::Arc;
use uuid::Uuid;

pub(crate) struct InferenceRunsDao {
    transactions: WorkflowTransactions,
}

impl InferenceRunsDao {
    pub(crate) fn new(client: Arc<dyn TransactionClient>) -> Self {
        Self {
            transactions: WorkflowTransactions::new(client),
        }
    }

    pub(crate) fn transaction<T>(
        &self,
        mode: TransactionMode,
        body: impl FnOnce(InferenceRunStatements<'_, '_, '_>) -> Result<T, WorkError>,
    ) -> Result<T, WorkError> {
        self.transactions
            .run_work(mode, |tx| body(InferenceRunStatements { tx }))
    }
}

pub(crate) struct RunAdmission<'a> {
    pub(crate) conversation: Uuid,
    pub(crate) request_id: &'a str,
    pub(crate) model: &'a str,
    pub(crate) fingerprint: &'a str,
    pub(crate) messages: &'a Value,
    pub(crate) settings: &'a Value,
    pub(crate) explicit_conversation: bool,
}

/// Candidate identity and the result columns used by its selected transition.
pub(crate) struct PendingRun {
    pub(crate) id: Uuid,
    pub(crate) conversation: Uuid,
    pub(crate) status: String,
    pub(crate) attempt_token: Option<Uuid>,
    row: DatabaseRow,
}

impl PendingRun {
    pub(crate) fn expired(&self) -> Result<bool, WorkError> {
        col(&self.row, "expired")
    }

    pub(crate) fn attempt(&self) -> Result<i32, WorkError> {
        col(&self.row, "attempt_no")
    }
}

pub(crate) struct InferenceRunStatements<'a, 't, 'c> {
    tx: &'a mut Tx<'t, 'c>,
}

impl InferenceRunStatements<'_, '_, '_> {
    pub(crate) fn admit(
        &mut self,
        admission: RunAdmission<'_>,
    ) -> Result<Option<Value>, WorkError> {
        self.tx
            .call_void("SELECT pg_advisory_xact_lock(20261112,2)", &[])
            .map_err(work_err)?;
        self.tx
            .call_json(
                "SELECT forge_pg_proxy_api.ide_run_admit($1,$2,$3,$4,$5,$6,true,NULL,NULL,NULL,NULL,true,$7)",
                &[
                    &admission.conversation,
                    &admission.request_id,
                    &admission.model,
                    &admission.fingerprint,
                    &admission.messages,
                    &admission.settings,
                    &admission.explicit_conversation,
                ],
            )
            .map_err(work_err)
    }

    pub(crate) fn detail(&mut self, id: Uuid, owner: &str) -> Result<Option<Value>, WorkError> {
        self.tx.call_json("SELECT to_jsonb(t) FROM (SELECT r.id run_id,r.conversation_id,r.status,r.model_id model,
            r.ide_chat_id chat_id,r.ide_chat_revision revision,
            CASE WHEN r.status='completed' THEN (SELECT m.content FROM forge_agent.messages m WHERE m.conversation_id=r.conversation_id AND m.run_id=r.id AND m.role='assistant' ORDER BY m.position DESC LIMIT 1) END answer,
            CASE WHEN r.status='completed' THEN (SELECT e.data->>'finish_reason' FROM forge_agent.run_events e WHERE e.run_id=r.id AND e.event_type='completed' ORDER BY e.sequence DESC LIMIT 1) END finish_reason
            FROM forge_agent.runs r JOIN forge_agent.conversations c ON c.id=r.conversation_id
            LEFT JOIN forge_agent.ide_chats h ON (h.owner_id,h.id)=(r.ide_chat_owner_id,r.ide_chat_id)
            WHERE r.id=$1 AND c.owner_id=$2 AND r.mail_thread_id IS NULL AND (r.ide_chat_id IS NULL OR (h.removed_at IS NULL AND (h.expires_at IS NULL OR h.expires_at>clock_timestamp())))) t",
            &[&id, &owner]).map_err(work_err)
    }

    pub(crate) fn events(&mut self, id: Uuid, after: i64) -> Result<Option<Value>, WorkError> {
        let sql = "SELECT coalesce(jsonb_agg(to_jsonb(page) ORDER BY sequence),'[]'::jsonb) FROM (
                SELECT sequence,event_type AS type,data-'fingerprint' AS data,(to_char(recorded_at AT TIME ZONE 'UTC','YYYY-MM-DD\"T\"HH24:MI:SS') || CASE WHEN extract(microseconds FROM recorded_at)::bigint % 1000000=0 THEN '' ELSE to_char(recorded_at,'.US') END || '+00:00') AS recorded_at
                FROM forge_agent.run_events WHERE run_id=$1 AND sequence>$2 ORDER BY sequence LIMIT 100) page";
        self.tx.call_json(sql, &[&id, &after]).map_err(work_err)
    }

    pub(crate) fn next_candidate(&mut self, owner: &str) -> Result<Option<PendingRun>, WorkError> {
        let rows = self.tx.query_rows("SELECT r.id,r.conversation_id,r.status,r.attempt_token,r.attempt_no,
                r.run_deadline<=clock_timestamp() AS expired FROM forge_agent.runs r JOIN forge_agent.conversations c ON c.id=r.conversation_id
                WHERE c.owner_id=$1 AND r.distributed AND r.ide_chat_id IS NULL AND r.mail_thread_id IS NULL AND
                ((r.status='result_ready' AND EXISTS(SELECT FROM forge_agent.inference_results i WHERE i.run_id=r.id AND i.attempt_token=r.attempt_token))
                OR (r.status IN ('queued','running') AND (r.run_deadline<=clock_timestamp() OR r.lease_until<=clock_timestamp())))
                ORDER BY r.created_at,r.id FOR UPDATE OF r SKIP LOCKED LIMIT 1", &[&owner]).map_err(work_err)?;
        let Some(row) = rows.into_iter().next() else {
            return Ok(None);
        };
        Ok(Some(PendingRun {
            id: col(&row, "id")?,
            conversation: col(&row, "conversation_id")?,
            status: col(&row, "status")?,
            attempt_token: col(&row, "attempt_token")?,
            row,
        }))
    }

    pub(crate) fn result(&mut self, pending: &PendingRun) -> Result<Option<Value>, WorkError> {
        self.tx.call_json(
            "SELECT outcome FROM forge_agent.inference_results WHERE run_id=$1 AND attempt_token=$2",
            &[&pending.id, &pending.attempt_token],
        ).map_err(work_err)
    }

    pub(crate) fn requeue(&mut self, id: Uuid) -> Result<bool, WorkError> {
        self.tx.execute_count("UPDATE forge_agent.runs SET status='queued',next_attempt_at=clock_timestamp()+attempt_no*interval '5 seconds',
                    attempt_token=NULL,lease_owner=NULL,lease_until=NULL,accepted_result_hash=NULL WHERE id=$1 AND attempt_no<3 AND run_deadline>clock_timestamp()+attempt_no*interval '5 seconds'", &[&id]).map(|count| count == 1).map_err(work_err)
    }

    pub(crate) fn notify_jobs(&mut self) -> Result<(), WorkError> {
        self.tx
            .call_void("SELECT pg_notify('forge_agent_jobs','')", &[])
            .map_err(work_err)
    }

    pub(crate) fn finish(&mut self, id: Uuid, status: &str) -> Result<(), WorkError> {
        self.tx
            .call_void(
                "UPDATE forge_agent.runs SET status=$2 WHERE id=$1",
                &[&id, &status],
            )
            .map_err(work_err)
    }

    pub(crate) fn append_answer(
        &mut self,
        run: Uuid,
        conversation: Uuid,
        answer: &str,
    ) -> Result<(), WorkError> {
        self.tx.call_void("INSERT INTO forge_agent.messages(conversation_id,position,run_id,role,content)
                    SELECT $1,coalesce(max(position),0)+1,$2,'assistant',$3 FROM forge_agent.messages WHERE conversation_id=$1", &[&conversation, &run, &answer]).map_err(work_err)
    }

    pub(crate) fn append_event(
        &mut self,
        run: Uuid,
        kind: &str,
        data: &Value,
    ) -> Result<(), WorkError> {
        self.tx.call_void("INSERT INTO forge_agent.run_events(run_id,sequence,event_type,data) SELECT $1,coalesce(max(sequence),0)+1,$2,$3
                FROM forge_agent.run_events WHERE run_id=$1", &[&run, &kind, data]).map_err(work_err)
    }

    pub(crate) fn notify_events(&mut self) -> Result<(), WorkError> {
        self.tx
            .call_void("SELECT pg_notify('forge_agent_events','')", &[])
            .map_err(work_err)
    }

    pub(crate) fn remove_result(&mut self, id: Uuid) -> Result<(), WorkError> {
        self.tx
            .call_void(
                "DELETE FROM forge_agent.inference_results WHERE run_id=$1",
                &[&id],
            )
            .map_err(work_err)
    }
}
