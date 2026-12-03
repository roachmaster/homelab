//! External workflow retry-event admission and evidence queries.

use serde_json::Value;
use tokio_postgres::types::ToSql;
use uuid::Uuid;

use forge_work::retry_events::RetryEvents;
use forge_work::work_error::WorkError;

use crate::work_common::work_err;

use super::scope::ExternalTxImpl;

impl RetryEvents for ExternalTxImpl<'_, '_, '_, '_> {
    fn observe_failure(
        &mut self,
        scope: &forge_work::retry_events::RetryScope,
        kind: &str,
        source_id: &str,
        digest: &str,
        passed_kinds: &[String],
        phase_id: &str,
        passed_phase_ids: &[String],
    ) -> Result<Value, WorkError> {
        use forge_work::retry_events::{scope_args, validate_proof, RETRY_EVENT_KINDS};
        validate_proof(kind, source_id, digest).map_err(invalid)?;
        let mut seen = std::collections::HashSet::new();
        if passed_kinds.iter().any(|passed| {
            !seen.insert(passed.clone())
                || passed == kind
                || !RETRY_EVENT_KINDS.contains(&passed.as_str())
        }) {
            return Err(invalid("Invalid trusted passed stages".to_string()));
        }
        let (project, scope_kind, scope_id) = scope_args(self.owner, scope).map_err(invalid)?;
        let passed: Vec<String> = passed_kinds.to_vec();
        let passed_phases: Vec<String> = passed_phase_ids.to_vec();
        let params: &[&(dyn ToSql + Sync)] = &[
            &project,
            &scope_kind,
            &scope_id,
            &kind,
            &source_id,
            &digest,
            &passed,
            &phase_id,
            &passed_phases,
        ];
        self.tx
            .call_json(
                "SELECT forge_agent.retry_event_observe($1,$2,$3,$4,$5,$6,$7,$8,$9) AS event",
                params,
            )
            .map_err(work_err)
            .map(|value| value.unwrap_or(Value::Null))
    }

    fn reserve(&mut self, event_id: Uuid, action_key: &str) -> Result<Value, WorkError> {
        if action_key.is_empty()
            || action_key.len() > 256
            || action_key.chars().any(|c| (c as u32) < 32)
        {
            return Err(invalid("Invalid retry admission key".to_string()));
        }
        let params: &[&(dyn ToSql + Sync)] = &[&event_id, &action_key];
        self.tx
            .call_json(
                "SELECT forge_agent.retry_event_reserve($1,$2) AS event",
                params,
            )
            .map_err(work_err)
            .map(|value| value.unwrap_or(Value::Null))
    }

    fn resolve_verified(
        &mut self,
        scope: &forge_work::retry_events::RetryScope,
        kind: &str,
        source_id: &str,
        digest: &str,
        phase_id: Option<&str>,
    ) -> Result<Value, WorkError> {
        use forge_work::retry_events::{scope_args, validate_proof};
        validate_proof(kind, source_id, digest).map_err(invalid)?;
        let (project, scope_kind, scope_id) = scope_args(self.owner, scope).map_err(invalid)?;
        let params: &[&(dyn ToSql + Sync)] = &[
            &project,
            &scope_kind,
            &scope_id,
            &kind,
            &source_id,
            &digest,
            &phase_id,
        ];
        self.tx
            .call_json(
                "SELECT forge_agent.retry_event_resolve($1,$2,$3,$4,$5,$6,$7) AS event",
                params,
            )
            .map_err(work_err)
            .map(|value| value.unwrap_or(Value::Null))
    }

    fn resolve_open_scope(
        &mut self,
        scope: &forge_work::retry_events::RetryScope,
    ) -> Result<i64, WorkError> {
        use forge_work::retry_events::scope_args;
        let (project, scope_kind, scope_id) = scope_args(self.owner, scope).map_err(invalid)?;
        let available: bool = self
            .tx
            .call_bool(
                "SELECT to_regprocedure('forge_agent.retry_event_resolve_open_scope(text,text,uuid)') IS NOT NULL AS available",
                &[],
            )
            .map_err(work_err)?;
        if !available {
            return Ok(0);
        }
        let params: &[&(dyn ToSql + Sync)] = &[&project, &scope_kind, &scope_id];
        self.tx
            .call_scalar::<i32>(
                "SELECT forge_agent.retry_event_resolve_open_scope($1,$2,$3) AS resolved",
                params,
            )
            .map_err(work_err)
            .map(|value: Option<i32>| value.map(i64::from).unwrap_or(0))
    }

    fn adopt_legacy(
        &mut self,
        event_id: Uuid,
        used: i64,
        source_id: &str,
        digest: &str,
    ) -> Result<Value, WorkError> {
        use forge_work::retry_events::validate_proof;
        if !(0..=forge_work::retry_policy::AGENT_RETRY_LIMIT).contains(&used) {
            return Err(invalid("Invalid retained event count".to_string()));
        }
        validate_proof("planning", source_id, digest).map_err(invalid)?;
        let used =
            i32::try_from(used).map_err(|_| invalid("Invalid retained event count".to_string()))?;
        let params: &[&(dyn ToSql + Sync)] = &[&event_id, &used, &source_id, &digest];
        self.tx
            .call_json(
                "SELECT forge_agent.retry_event_adopt_legacy($1,$2,$3,$4) AS event",
                params,
            )
            .map_err(work_err)
            .map(|value| value.unwrap_or(Value::Null))
    }

    fn bind_review(
        &mut self,
        review_id: Uuid,
        event_id: Uuid,
        action_key: &str,
    ) -> Result<(), WorkError> {
        let params: &[&(dyn ToSql + Sync)] = &[&review_id, &event_id, &action_key];
        self.tx
            .call_void(
                "SELECT forge_agent.retry_event_bind_review($1,$2,$3)",
                params,
            )
            .map_err(work_err)
    }

    fn get(&mut self, event_id: Uuid) -> Result<Value, WorkError> {
        let params: &[&(dyn ToSql + Sync)] = &[&event_id];
        self.tx
            .call_json("SELECT forge_agent.retry_event_get($1) AS event", params)
            .map_err(work_err)
            .map(|value| value.unwrap_or(Value::Null))
    }

    fn project(
        &mut self,
        scope: &forge_work::retry_events::RetryScope,
    ) -> Result<Option<Value>, WorkError> {
        use forge_work::retry_events::scope_args;
        let (project, scope_kind, scope_id) = scope_args(self.owner, scope).map_err(invalid)?;
        let available: bool = self
            .tx
            .call_bool(
                "SELECT to_regprocedure('forge_agent.retry_event_project(text,text,uuid)') IS NOT NULL AS available",
                &[],
            )
            .map_err(work_err)?;
        if !available {
            return Ok(None);
        }
        let params: &[&(dyn ToSql + Sync)] = &[&project, &scope_kind, &scope_id];
        self.tx
            .call_json(
                "SELECT forge_agent.retry_event_project($1,$2,$3) AS event",
                params,
            )
            .map_err(work_err)
    }
}

fn invalid(message: String) -> WorkError {
    WorkError::store(message)
}
