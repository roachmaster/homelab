//! Pg adapter for the merge / post-merge / release worker
//! store ports (work_worker_store's delivery family over
//! forge_coding_reconciler_api). A fresh session per call, so
//! the ports can be shared with the workers' heartbeat
//! threads. Disposable PostgreSQL tests exercise actual scalar decoding and
//! lease fences; production credentials and services are not test fixtures.

use forge_core::provider::Factory;
use forge_work::publication::delivery_stores::{
    ReleaseRefAttempt, ReleaseRefOutcome, ReleaseRefTarget,
};
use serde_json::Value;
use uuid::Uuid;

use forge_work::publication::delivery_stores::{
    DeliveryStorePort, MergeStorePort, NativeMergeFailureError, PostMergeStorePort,
    StageEvidencePort,
};
use forge_work::publication::post_merge::verification_action_id;
use forge_work::publication::publication_clients::ProviderError;

use crate::boot::DatabaseSessionFactory;
use crate::config::PgConfig;
use crate::error::AdapterError;
use crate::reconciler::ReconcilerApi;

pub struct PgDeliveryWorkers {
    sessions: DatabaseSessionFactory,
}

impl PgDeliveryWorkers {
    pub fn new(config: PgConfig) -> Self {
        Self::with_sessions(DatabaseSessionFactory::new(config))
    }

    pub fn with_sessions(sessions: DatabaseSessionFactory) -> Self {
        Self { sessions }
    }

    fn api(&self) -> Result<ReconcilerApi, AdapterError> {
        Ok(ReconcilerApi::new(self.sessions.create()?))
    }
}

fn provider_error(error: AdapterError) -> ProviderError {
    match error {
        AdapterError::OutcomeConflict(_) => {
            ProviderError::Other("OutcomeConflictError".to_string())
        }
        other => ProviderError::Other(other.to_string()),
    }
}

fn validate_identifier(value: &str, label: &str) -> Result<String, ProviderError> {
    let valid = !value.is_empty()
        && value.len() <= 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'-'));
    if valid {
        Ok(value.to_string())
    } else {
        Err(ProviderError::Other(format!("Invalid work {label}")))
    }
}

fn coerce_uuid(job: &Value, key: &str) -> Result<Uuid, ProviderError> {
    let text = job[key].as_str().unwrap_or_default();
    Uuid::parse_str(text).map_err(|_| ProviderError::Other(format!("Invalid {key}: not a uuid")))
}

fn delivery_lease(job: &Value, key: &str) -> Result<(Uuid, i32, Uuid), ProviderError> {
    let generation = job["generation"]
        .as_i64()
        .and_then(forge_work::publication::delivery_stores::lease_generation)
        .ok_or_else(|| ProviderError::Other("Invalid delivery lease generation".into()))?;
    Ok((
        coerce_uuid(job, key)?,
        generation,
        coerce_uuid(job, "lease_token")?,
    ))
}

fn resolve_open_native_retries(
    tx: &mut crate::tx::Tx<'_, '_>,
    project_alias: Option<&str>,
    workflow_id: Option<&str>,
) -> Result<(), AdapterError> {
    let (Some(project), Some(workflow)) = (project_alias, workflow_id) else {
        return Ok(());
    };
    if project.is_empty() || workflow.is_empty() {
        return Ok(());
    }
    let workflow_uuid = match Uuid::parse_str(workflow) {
        Ok(parsed) => parsed,
        Err(_) => return Ok(()),
    };
    let rows = tx.query_rows(
        "SELECT to_regprocedure('forge_coding_reconciler_api.retry_event_resolve_open_scope(text,text,uuid)') IS NOT NULL AS present",
        &[],
    )?;
    let present = rows
        .first()
        .map(|row| row.get::<_, bool>("present"))
        .unwrap_or(false);
    if present {
        tx.call_scalar::<i32>(
            "SELECT forge_coding_reconciler_api.retry_event_resolve_open_scope($1, 'native_workflow', $2)",
            &[&project, &workflow_uuid],
        )?;
    }
    Ok(())
}

impl MergeStorePort for PgDeliveryWorkers {
    fn merge_claim(&self, worker_id: &str) -> Result<Option<Value>, ProviderError> {
        let worker_id = validate_identifier(worker_id, "worker_id")?;
        let mut api = self.api().map_err(provider_error)?;
        api.call_json_params(
            "SELECT forge_coding_reconciler_api.merge_claim_v2($1)",
            &[&worker_id],
        )
        .map_err(provider_error)
    }

    fn merge_renew(&self, job: &Value) -> Result<bool, ProviderError> {
        let merge_id = coerce_uuid(job, "merge_id")?;
        let token = coerce_uuid(job, "lease_token")?;
        let mut api = self.api().map_err(provider_error)?;
        api.call_bool_params(
            "SELECT forge_coding_reconciler_api.merge_renew($1, $2)",
            &[&merge_id, &token],
        )
        .map_err(provider_error)
    }

    fn merge_intent(&self, job: &Value, intent: &Value) -> Result<Value, ProviderError> {
        if !intent.is_object() {
            return Err(ProviderError::Other("Invalid merge intent".to_string()));
        }
        let merge_id = coerce_uuid(job, "merge_id")?;
        let token = coerce_uuid(job, "lease_token")?;
        let mut api = self.api().map_err(provider_error)?;
        let result = api
            .call_json_params(
                "SELECT forge_coding_reconciler_api.merge_intent($1, $2, $3)",
                &[&merge_id, &token, intent],
            )
            .map_err(provider_error)?;
        result.ok_or_else(|| ProviderError::Other("merge_intent returned no row".to_string()))
    }

    fn merge_observed_base(&self, job: &Value, observed: &str) -> Result<bool, ProviderError> {
        let id = coerce_uuid(job, "merge_id")?;
        let token = coerce_uuid(job, "lease_token")?;
        self.api()
            .map_err(provider_error)?
            .call_bool_params(
                "SELECT forge_coding_reconciler_api.merge_observed_base($1, $2, $3)",
                &[&id, &token, &observed],
            )
            .map_err(provider_error)
    }

    fn merge_finish(
        &self,
        job: &Value,
        status: &str,
        receipt: &Value,
    ) -> Result<Value, ProviderError> {
        if !matches!(status, "merged" | "handoff" | "needs_reconcile") || !receipt.is_object() {
            return Err(ProviderError::Other("Invalid merge outcome".to_string()));
        }
        let merge_id = coerce_uuid(job, "merge_id")?;
        let token = coerce_uuid(job, "lease_token")?;
        let project = job["project_alias"].as_str().map(str::to_string);
        let workflow = job["workflow_id"].as_str().map(str::to_string);
        let mut session = self.sessions.create().map_err(provider_error)?;
        let result = session
            .in_tx(|tx| {
                let result = tx.call_json(
                    "SELECT forge_coding_reconciler_api.merge_finish($1, $2, $3, $4)",
                    &[&merge_id, &token, &status, receipt],
                )?;
                resolve_open_native_retries(tx, project.as_deref(), workflow.as_deref())?;
                Ok(result)
            })
            .map_err(provider_error)?;
        result.ok_or_else(|| ProviderError::Other("merge_finish returned no row".to_string()))
    }

    fn native_merge_failure(
        &self,
        job: &Value,
        outcome: &Value,
    ) -> Result<Value, NativeMergeFailureError> {
        if !outcome.is_object() {
            return Err(NativeMergeFailureError::Other(
                "Invalid native merge failure".to_string(),
            ));
        }
        let mut outcome = outcome.clone();
        let findings = forge_work::feedback::validate_findings(
            outcome.get("findings").unwrap_or(&Value::Array(Vec::new())),
            true,
        )
        .map_err(|error| NativeMergeFailureError::Other(error.0.to_string()))?;
        outcome["findings"] = Value::Array(findings);
        let merge_id = coerce_uuid(job, "merge_id")
            .map_err(|error| NativeMergeFailureError::Other(format!("{error:?}")))?;
        let token = coerce_uuid(job, "lease_token")
            .map_err(|error| NativeMergeFailureError::Other(format!("{error:?}")))?;
        let project = job["project_alias"].as_str().map(str::to_string);
        let workflow = job["workflow_id"].as_str().map(str::to_string);
        let mut session = self.sessions.create().map_err(|error| match error {
            AdapterError::OutcomeConflict(_) => NativeMergeFailureError::Conflict,
            AdapterError::Unavailable(message) => NativeMergeFailureError::Connection(message),
            other => NativeMergeFailureError::Other(other.to_string()),
        })?;
        let result = session
            .in_tx(|tx| {
                let result = tx.call_json(
                    "SELECT forge_coding_reconciler_api.native_merge_failure($1, $2, $3)",
                    &[&merge_id, &token, &outcome],
                )?;
                let result = result.unwrap_or(Value::Null);
                if result["status"].as_str() == Some("handoff") {
                    let workflow = result["workflow_id"]
                        .as_str()
                        .map(str::to_string)
                        .or_else(|| workflow.clone());
                    resolve_open_native_retries(tx, project.as_deref(), workflow.as_deref())?;
                }
                Ok(Some(result))
            })
            .map_err(|error| match error {
                AdapterError::OutcomeConflict(_) => NativeMergeFailureError::Conflict,
                AdapterError::Unavailable(message) => NativeMergeFailureError::Connection(message),
                other => NativeMergeFailureError::Other(other.to_string()),
            })?;
        result.ok_or_else(|| {
            NativeMergeFailureError::Other("native_merge_failure returned no row".to_string())
        })
    }
}

/// The _delivery_call family: P0006 surfaces as an outcome
/// conflict (mapped in provider_error).
impl PgDeliveryWorkers {
    fn delivery_call(
        &self,
        name: &str,
        params: &[&(dyn tokio_postgres::types::ToSql + Sync)],
    ) -> Result<Option<Value>, ProviderError> {
        let placeholders = (1..=params.len())
            .map(|index| format!("${index}"))
            .collect::<Vec<_>>()
            .join(", ");
        let select = format!("SELECT forge_coding_reconciler_api.{name}({placeholders})");
        let mut api = self.api().map_err(provider_error)?;
        api.call_json_params(&select, params)
            .map_err(provider_error)
    }

    fn claim_main_verification(
        &self,
        worker_id: &str,
        delivery: bool,
    ) -> Result<Option<Value>, ProviderError> {
        let worker_id = validate_identifier(worker_id, "worker_id")?;
        let mut api = self.api().map_err(provider_error)?;
        let has_retry = api.call_bool_params(
            "SELECT COALESCE(has_function_privilege(to_regprocedure('forge_coding_reconciler_api.main_verification_claim(text,boolean)'), 'EXECUTE'), false)",
            &[],
        ).map_err(provider_error)?;
        if has_retry {
            return api
                .call_json_params(
                    "SELECT forge_coding_reconciler_api.main_verification_claim($1, $2)",
                    &[&worker_id, &delivery],
                )
                .map_err(provider_error);
        }
        let legacy = if delivery {
            "SELECT forge_coding_reconciler_api.delivery_claim($1)"
        } else {
            "SELECT forge_coding_reconciler_api.post_merge_claim($1)"
        };
        api.call_json_params(legacy, &[&worker_id])
            .map_err(provider_error)
    }

    fn checkpoint_main_verification(
        &self,
        job: &Value,
        request: &Value,
        legacy: &str,
    ) -> Result<bool, ProviderError> {
        let (id, generation, token) = delivery_lease(job, "post_merge_id")?;
        let action = verification_action_id(job).map_err(ProviderError::Other)?;
        let prepare = Uuid::new_v5(&action, b"prepare-v1").to_string();
        if !request.is_object()
            || request["action_id"].as_str() != Some(action.to_string().as_str())
            || request["prepare_action_id"].as_str() != Some(prepare.as_str())
        {
            return Err(ProviderError::Other(
                "Invalid main verification preparation identity".into(),
            ));
        }
        let method = if job["verification_attempt_id"].is_null() {
            legacy
        } else {
            "main_verification_checkpoint"
        };
        self.delivery_bool(method, &[&id, &generation, &token, request])
    }

    fn finish_main_verification(
        &self,
        job: &Value,
        status: &str,
        receipt: &Value,
        summary: &str,
        legacy: &str,
    ) -> Result<bool, ProviderError> {
        let (id, generation, token) = delivery_lease(job, "post_merge_id")?;
        let method = if job["verification_attempt_id"].is_null() {
            legacy
        } else {
            "main_verification_finish"
        };
        self.delivery_bool(
            method,
            &[&id, &generation, &token, &status, receipt, &summary],
        )
    }

    fn retry_main_verification(&self, job: &Value, cleanup: &Value) -> Result<bool, ProviderError> {
        let (id, generation, token) = delivery_lease(job, "post_merge_id")?;
        self.delivery_bool(
            "main_verification_retry",
            &[&id, &generation, &token, cleanup],
        )
    }

    fn delivery_bool(
        &self,
        name: &str,
        params: &[&(dyn tokio_postgres::types::ToSql + Sync)],
    ) -> Result<bool, ProviderError> {
        let placeholders = (1..=params.len())
            .map(|index| format!("${index}"))
            .collect::<Vec<_>>()
            .join(", ");
        let select = format!("SELECT forge_coding_reconciler_api.{name}({placeholders})");
        let mut api = self.api().map_err(provider_error)?;
        api.call_bool_params(&select, params)
            .map_err(provider_error)
    }
}

impl DeliveryStorePort for PgDeliveryWorkers {
    fn delivery_available(&self, owner: &str) -> Result<bool, ProviderError> {
        // Python compares the selected owner to the store's
        // owner first; the session's configured owner is the
        // store owner here.
        if owner != self.sessions.config().owner {
            return Ok(false);
        }
        self.delivery_bool("delivery_available", &[&owner])
    }

    fn delivery_claim(&self, worker_id: &str) -> Result<Option<Value>, ProviderError> {
        self.claim_main_verification(worker_id, true)
    }

    fn delivery_renew(&self, job: &Value) -> Result<bool, ProviderError> {
        let (id, generation, token) = delivery_lease(job, "post_merge_id")?;
        self.delivery_bool("delivery_renew", &[&id, &generation, &token])
    }

    fn delivery_start_allowed(&self, job: &Value) -> Result<bool, ProviderError> {
        let (id, generation, token) = delivery_lease(job, "post_merge_id")?;
        self.delivery_bool("delivery_start_allowed", &[&id, &generation, &token])
    }

    fn delivery_checkpoint(&self, job: &Value, request: &Value) -> Result<bool, ProviderError> {
        self.checkpoint_main_verification(job, request, "delivery_checkpoint")
    }

    fn delivery_finish(
        &self,
        job: &Value,
        status: &str,
        receipt: &Value,
        summary: &str,
    ) -> Result<bool, ProviderError> {
        self.finish_main_verification(job, status, receipt, summary, "delivery_finish")
    }

    fn delivery_retry_verification(
        &self,
        job: &Value,
        cleanup: &Value,
    ) -> Result<bool, ProviderError> {
        self.retry_main_verification(job, cleanup)
    }

    fn delivery_project_head(&self, project_alias: &str) -> Result<Option<Value>, ProviderError> {
        let alias = validate_identifier(project_alias, "project_alias")?;
        self.delivery_call("delivery_project_head", &[&alias])
    }

    fn delivery_observe(
        &self,
        project_alias: &str,
        repository: &str,
        commit_sha: &str,
        tree_sha: &str,
        expected_previous_commit: Option<&str>,
    ) -> Result<Value, ProviderError> {
        let alias = validate_identifier(project_alias, "project_alias")?;
        let previous = expected_previous_commit.map(|value| value.to_string());
        let value = self.delivery_call(
            "observe_release_work",
            &[&alias, &repository, &commit_sha, &tree_sha, &previous],
        )?;
        value.ok_or_else(|| ProviderError::Other("delivery_observe returned no row".to_string()))
    }

    fn record_release_candidate(
        &self,
        observation: forge_work::publication::delivery_stores::ObservedReleaseCandidate<'_>,
    ) -> Result<bool, ProviderError> {
        self.delivery_bool(
            "record_release_candidate",
            &[
                &observation.project,
                &observation.repository,
                &observation.verification,
                &observation.commit,
                &observation.tree,
                &observation.release_baseline,
            ],
        )
    }
    fn observe_release_head(
        &self,
        project: &str,
        repository: &str,
        promoted: &str,
        on_main: bool,
    ) -> Result<bool, ProviderError> {
        self.delivery_bool(
            "reconcile_promoted_ref",
            &[&project, &repository, &promoted, &on_main],
        )
    }
    fn next_release_ref(
        &self,
        project: &str,
        repository: &str,
    ) -> Result<Option<ReleaseRefTarget>, ProviderError> {
        self.delivery_call("next_release_ref", &[&project, &repository])?
            .map(|raw| {
                serde_json::from_value(raw)
                    .map_err(|_| ProviderError::Other("invalid release target".into()))
            })
            .transpose()
    }

    fn claim_release_ref(&self, a: &ReleaseRefAttempt<'_>) -> Result<bool, ProviderError> {
        self.delivery_bool(
            "claim_release_ref",
            &[
                &a.project,
                &a.repository,
                &a.commit,
                &a.tree,
                &a.previous,
                &a.token,
            ],
        )
    }
    fn finish_release_ref(
        &self,
        a: &ReleaseRefAttempt<'_>,
        observed: Option<&str>,
        outcome: ReleaseRefOutcome,
    ) -> Result<bool, ProviderError> {
        self.delivery_bool(
            "finish_release_ref",
            &[
                &a.project,
                &a.repository,
                &a.commit,
                &a.token,
                &observed,
                &outcome.as_str(),
            ],
        )
    }
    fn delivery_release_claim(&self, worker_id: &str) -> Result<Option<Value>, ProviderError> {
        let worker_id = validate_identifier(worker_id, "worker_id")?;
        self.delivery_call("delivery_release_claim", &[&worker_id])
    }

    fn delivery_release_renew(&self, job: &Value) -> Result<bool, ProviderError> {
        let (id, generation, token) = delivery_lease(job, "release_id")?;
        self.delivery_bool("delivery_release_renew", &[&id, &generation, &token])
    }

    fn delivery_release_start_allowed(&self, job: &Value) -> Result<bool, ProviderError> {
        let (id, generation, token) = delivery_lease(job, "release_id")?;
        self.delivery_bool(
            "delivery_release_start_allowed",
            &[&id, &generation, &token],
        )
    }

    fn delivery_release_checkpoint(
        &self,
        job: &Value,
        plan: &Value,
    ) -> Result<bool, ProviderError> {
        let (id, generation, token) = delivery_lease(job, "release_id")?;
        self.delivery_bool(
            "delivery_release_checkpoint",
            &[&id, &generation, &token, plan],
        )
    }

    fn delivery_release_finish(
        &self,
        job: &Value,
        status: &str,
        receipt: &Value,
        summary: &str,
    ) -> Result<bool, ProviderError> {
        let (id, generation, token) = delivery_lease(job, "release_id")?;
        self.delivery_bool(
            "delivery_release_finish",
            &[&id, &generation, &token, &status, receipt, &summary],
        )
    }
}

impl PostMergeStorePort for PgDeliveryWorkers {
    fn post_merge_claim(&self, worker_id: &str) -> Result<Option<Value>, ProviderError> {
        self.claim_main_verification(worker_id, false)
    }

    fn post_merge_renew(&self, job: &Value) -> Result<bool, ProviderError> {
        let (id, generation, token) = delivery_lease(job, "post_merge_id")?;
        let mut api = self.api().map_err(provider_error)?;
        api.call_bool_params(
            "SELECT forge_coding_reconciler_api.post_merge_renew($1, $2, $3)",
            &[&id, &generation, &token],
        )
        .map_err(provider_error)
    }

    fn post_merge_start_allowed(&self, job: &Value) -> Result<bool, ProviderError> {
        let (id, generation, token) = delivery_lease(job, "post_merge_id")?;
        let mut api = self.api().map_err(provider_error)?;
        api.call_bool_params(
            "SELECT forge_coding_reconciler_api.post_merge_start_allowed($1, $2, $3)",
            &[&id, &generation, &token],
        )
        .map_err(provider_error)
    }

    fn post_merge_checkpoint(&self, job: &Value, request: &Value) -> Result<bool, ProviderError> {
        self.checkpoint_main_verification(job, request, "post_merge_checkpoint")
    }

    fn post_merge_retry(&self, job: &Value, cleanup: &Value) -> Result<bool, ProviderError> {
        self.retry_main_verification(job, cleanup)
    }

    fn post_merge_finish(
        &self,
        job: &Value,
        status: &str,
        receipt: &Value,
        summary: &str,
    ) -> Result<bool, ProviderError> {
        if !matches!(status, "pending" | "passed" | "failed" | "superseded") || !receipt.is_object()
        {
            return Err(ProviderError::Other(
                "Invalid post-merge result".to_string(),
            ));
        }
        if summary.len() > 4096 {
            return Err(ProviderError::Other(
                "Invalid post-merge summary".to_string(),
            ));
        }
        self.finish_main_verification(job, status, receipt, summary, "post_merge_finish")
    }
}

impl PgDeliveryWorkers {
    /// Opt-in startup probe; an unprovisioned historical
    /// schema stays inert (post_merge_available).
    pub fn post_merge_available(&self, owner: &str) -> Result<bool, ProviderError> {
        if owner != self.sessions.config().owner {
            return Ok(false);
        }
        let mut session = self.sessions.create().map_err(provider_error)?;
        let available = session
            .in_tx(|tx| {
                let rows = tx.query_rows(
                    "SELECT to_regprocedure('forge_coding_reconciler_api.post_merge_available(text)') IS NOT NULL AS present",
                    &[],
                )?;
                let present = rows
                    .first()
                    .map(|row| row.get::<_, bool>("present"))
                    .unwrap_or(false);
                if !present {
                    return Ok(false);
                }
                tx.call_bool(
                    "SELECT forge_coding_reconciler_api.post_merge_available($1)",
                    &[&owner],
                )
            })
            .map_err(provider_error)?;
        Ok(available)
    }

    /// Persist immutable per-stage CI/CD evidence and bounded
    /// redacted log chunks (record_jenkins_stage_evidence).
    pub fn record_jenkins_stage_evidence(
        &self,
        evidence: &Value,
        chunks: &[Value],
    ) -> Result<Value, ProviderError> {
        if !evidence.is_object() {
            return Err(ProviderError::Other("Invalid stage evidence".to_string()));
        }
        let chunks = Value::Array(chunks.to_vec());
        let mut api = self.api().map_err(provider_error)?;
        let result = api
            .call_json_params(
                "SELECT forge_coding_reconciler_api.record_jenkins_stage_evidence($1, $2)",
                &[&evidence, &chunks],
            )
            .map_err(provider_error)?;
        result.ok_or_else(|| {
            ProviderError::Other("record_jenkins_stage_evidence returned no row".to_string())
        })
    }
}

impl StageEvidencePort for PgDeliveryWorkers {
    fn record_stage_evidence(
        &mut self,
        evidence: &Value,
        chunks: &[Value],
    ) -> Result<Value, ProviderError> {
        self.record_jenkins_stage_evidence(evidence, chunks)
    }
}

#[cfg(test)]
#[path = "tests/delivery_workers_adapter_scalar.rs"]
mod scalar_tests;

#[cfg(test)]
#[path = "tests/delivery_workers_offline.rs"]
mod offline_tests;
