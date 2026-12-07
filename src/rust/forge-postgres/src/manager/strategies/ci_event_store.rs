//! Forge CI event admission, replay, delivery, and observation policy.

use crate::io_client::DatabaseRow;
use forge_ci_common::config::JenkinsConfig;
use forge_ci_common::events::{
    parse_utc_timestamp, validate_build_url, validate_commit_sha, validate_identifier,
    validate_int_range, validate_job_name, validate_sha256, JenkinsDeliveryRecord,
    JenkinsEventEmit, JenkinsEventKind, JenkinsEventRecord, VALID_DELIVERY_STATUSES,
};
use forge_ci_common::store::{
    delivery_scope, row_to_delivery, row_to_event, same_semantic_event, JenkinsListener,
    JenkinsStoreError, JenkinsStorePort, SqlBuilder, SqlValue, DELIVERIES_MAX_LIMIT,
    EVENTS_MAX_LIMIT,
};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::boot::{wake_provider, DatabaseSessionFactory};
use crate::config::PgConfig;
use crate::dao::{
    ci_event_transaction::{bind, db, lock_owner, lock_project, CiEventTransactions},
    ci_events, ci_observations,
};
use crate::io_client::{WakeChannel, WakeProvider};
use crate::manager::PgCiEventListener;

fn row_json(row: &DatabaseRow) -> Value {
    row.get::<_, Value>("j")
}

fn iso_utc(value: &Value) -> Option<String> {
    let raw = value.as_str()?;
    Some(parse_utc_timestamp(raw).unwrap_or_else(|_| raw.to_string()))
}

fn pg_int4(value: i64, label: &str) -> Result<i32, JenkinsStoreError> {
    i32::try_from(value).map_err(|_| JenkinsStoreError::Value(format!("Invalid {label}")))
}

fn pg_timestamp(value: &str) -> Result<chrono::DateTime<chrono::Utc>, JenkinsStoreError> {
    chrono::DateTime::parse_from_rfc3339(value)
        .map(|parsed| parsed.with_timezone(&chrono::Utc))
        .map_err(|_| JenkinsStoreError::Value("Invalid Jenkins timestamp".into()))
}

pub struct PgCiEventStore {
    config: JenkinsConfig,
    transactions: CiEventTransactions,
    notifications: std::sync::Arc<dyn WakeProvider>,
}

impl PgCiEventStore {
    pub fn new(config: JenkinsConfig, pg_config: PgConfig) -> Self {
        Self::with_sessions(config, DatabaseSessionFactory::new(pg_config))
    }

    pub fn with_sessions(config: JenkinsConfig, sessions: DatabaseSessionFactory) -> Self {
        let notifications = wake_provider(sessions.config().clone(), WakeChannel::CiEvents);
        Self::with_sessions_and_wake(config, sessions, notifications)
    }

    pub(crate) fn with_sessions_and_wake(
        config: JenkinsConfig,
        sessions: DatabaseSessionFactory,
        notifications: std::sync::Arc<dyn WakeProvider>,
    ) -> Self {
        Self {
            config,
            transactions: CiEventTransactions::new(sessions),
            notifications,
        }
    }

    fn require_admitted(
        &self,
        project_alias: &str,
        jenkins_instance: &str,
        job_name: &str,
        build_url: Option<&str>,
    ) -> Result<(), JenkinsStoreError> {
        if !self.config.allowed_projects.contains(project_alias) {
            return Err(JenkinsStoreError::rejected(403, "denied"));
        }
        let origin = self
            .config
            .instance_origin(jenkins_instance)
            .ok_or_else(|| JenkinsStoreError::rejected(403, "denied"))?;
        if !self.config.is_job_allowed(project_alias, job_name) {
            return Err(JenkinsStoreError::rejected(403, "denied"));
        }
        if let Some(build_url) = build_url {
            validate_build_url(build_url, Some(origin))
                .map_err(|_| JenkinsStoreError::rejected(400, "invalid_request"))?;
        }
        Ok(())
    }
}

impl JenkinsStorePort for PgCiEventStore {
    fn owner(&self) -> &str {
        &self.config.owner
    }

    fn emit(&mut self, event: &JenkinsEventEmit) -> Result<Value, JenkinsStoreError> {
        self.require_admitted(
            &event.project_alias,
            &event.jenkins_instance,
            &event.job_name,
            event.build_url.as_deref(),
        )?;
        let build_number = event
            .build_number
            .map(|value| pg_int4(value, "build_number"))
            .transpose()?;
        let duration_ms = event
            .duration_ms
            .map(|value| pg_int4(value, "duration_ms"))
            .transpose()?;
        let occurred_at = pg_timestamp(&event.occurred_at)?;
        let started_at = event.started_at.as_deref().map(pg_timestamp).transpose()?;
        let action_id = event
            .action_id
            .as_deref()
            .map(Uuid::parse_str)
            .transpose()
            .map_err(|_| JenkinsStoreError::Value("Invalid action_id".into()))?;
        let digest = event.payload_sha256();
        let subscribers = self
            .config
            .subscribed_consumers(&event.project_alias, event.event_kind);
        let config = &self.config;
        self.transactions.run(|tx| {
            // Capacity is owner-wide. Always take this before the project sequence lock.
            lock_owner(tx, &config.owner)?;
            lock_project(tx, &config.owner, &event.project_alias)?;
            if let Some(stored) = ci_events::existing(tx, &config.owner, event)? {
                if !same_semantic_event(event, &stored) {
                    return Err(JenkinsStoreError::rejected(409, "idempotency_conflict"));
                }
                let event_id = stored["event_id"].as_str().unwrap_or_default().to_string();
                let event_uuid = Uuid::parse_str(&event_id).map_err(|_| {
                    JenkinsStoreError::Unavailable("stored event_id is not a uuid".into())
                })?;
                let count = ci_events::delivery_count(tx, event_uuid)?;
                return Ok(json!({
                    "event_id": event_id,
                    "project_alias": stored["project_alias"],
                    "sequence": stored["sequence"],
                    "payload_sha256": stored["payload_sha256"],
                    "deduplicated": true,
                    "deliveries_queued": count,
                }));
            }
            let pending = ci_events::pending_count(tx, &config.owner)?;
            if pending + subscribers.len() as i64 > config.max_pending_deliveries {
                return Err(JenkinsStoreError::rejected(503, "queue_full"));
            }
            let input = ci_events::EventInsert {
                owner: &config.owner,
                sequence: ci_events::next_sequence(tx, &config.owner, &event.project_alias)?,
                event,
                build_number,
                duration_ms,
                occurred_at,
                started_at,
                action_id,
                digest: &digest,
            };
            let inserted = ci_events::insert(tx, &input)?;
            let event_id: String = inserted.get("event_id");
            let event_uuid = Uuid::parse_str(&event_id).map_err(|_| {
                JenkinsStoreError::Unavailable("inserted event_id is not a uuid".into())
            })?;
            for subscriber in &subscribers {
                let max_attempts = pg_int4(subscriber.max_attempts, "max_attempts")?;
                ci_events::enqueue(tx, &input, event_uuid, &subscriber.name, max_attempts)?;
            }
            ci_events::notify(tx)?;
            Ok(json!({
                "event_id": event_id,
                "project_alias": inserted.get::<_, String>("project_alias"),
                "sequence": inserted.get::<_, i64>("sequence"),
                "payload_sha256": inserted.get::<_, String>("payload_sha256"),
                "deduplicated": false,
                "deliveries_queued": subscribers.len(),
            }))
        })
    }

    fn list_events(
        &mut self,
        project_alias: &str,
        after_sequence: i64,
        limit: i64,
        job_name: Option<&str>,
        event_kind: Option<JenkinsEventKind>,
        commit_sha: Option<&str>,
    ) -> Result<Value, JenkinsStoreError> {
        validate_identifier(project_alias, "project_alias")?;
        if !self.config.allowed_projects.contains(project_alias) {
            return Err(JenkinsStoreError::rejected(403, "denied"));
        }
        validate_int_range(
            after_sequence,
            0,
            forge_ci_common::events::MAX_SEQUENCE,
            "after_sequence",
        )?;
        validate_int_range(limit, 1, EVENTS_MAX_LIMIT, "limit")?;
        let mut builder = SqlBuilder::default();
        let p_owner = builder.param(SqlValue::Text(self.config.owner.clone()));
        let p_project = builder.param(SqlValue::Text(project_alias.to_string()));
        let p_after = builder.param(SqlValue::Int(after_sequence));
        let mut clauses = vec![
            format!("owner_id = {p_owner}"),
            format!("project_alias = {p_project}"),
            format!("sequence > {p_after}"),
        ];
        if let Some(job_name) = job_name {
            validate_job_name(job_name)?;
            let param = builder.param(SqlValue::Text(job_name.to_string()));
            clauses.push(format!("job_name = {param}"));
        }
        if let Some(kind) = event_kind {
            let param = builder.param(SqlValue::Text(kind.value().to_string()));
            clauses.push(format!("event_kind = {param}"));
        }
        if let Some(commit_sha) = commit_sha {
            validate_commit_sha(commit_sha)?;
            let param = builder.param(SqlValue::Text(commit_sha.to_string()));
            clauses.push(format!("commit_sha = {param}"));
        }
        let p_limit = builder.param(SqlValue::Int(limit + 1));
        let sql = format!(
            "SELECT to_jsonb(e) AS j FROM forge_agent.jenkins_events e \
             WHERE {} ORDER BY sequence ASC LIMIT {p_limit}",
            clauses.join(" AND ")
        );
        let params = bind(&builder.params);
        let rows = self
            .transactions
            .run(|tx| db(tx.query_rows(&sql, &params)))?;
        let has_more = rows.len() as i64 > limit;
        let mut events = Vec::new();
        for row in rows.iter().take(limit as usize) {
            events.push(row_to_event(&row_json(row))?.to_dict());
        }
        let next_after = events
            .last()
            .map(|event| event["sequence"].clone())
            .unwrap_or_else(|| {
                if after_sequence > 0 {
                    json!(after_sequence)
                } else {
                    Value::Null
                }
            });
        Ok(json!({
            "project_alias": project_alias,
            "events": events,
            "has_more": has_more,
            "next_after_sequence": next_after,
        }))
    }

    fn get_event(
        &mut self,
        project_alias: &str,
        event_id: &str,
    ) -> Result<Value, JenkinsStoreError> {
        validate_identifier(project_alias, "project_alias")?;
        if !self.config.allowed_projects.contains(project_alias) {
            return Err(JenkinsStoreError::rejected(403, "denied"));
        }
        let event_uuid = Uuid::parse_str(event_id)
            .map_err(|_| JenkinsStoreError::Value("Invalid event_id".to_string()))?;
        let owner = self.config.owner.clone();
        let (event_row, delivery_rows) = self.transactions.run(|tx| {
            let events = db(tx.query_rows(
                "SELECT to_jsonb(e) AS j FROM forge_agent.jenkins_events e \
                 WHERE owner_id = $1 AND project_alias = $2 AND event_id = $3",
                &[&owner, &project_alias, &event_uuid],
            ))?;
            let Some(event_row) = events.into_iter().next() else {
                return Err(JenkinsStoreError::rejected(404, "not_found"));
            };
            let deliveries = db(tx.query_rows(
                "SELECT to_jsonb(d) AS j FROM forge_agent.jenkins_event_deliveries d \
                 WHERE owner_id = $1 AND event_id = $2 ORDER BY consumer_name ASC",
                &[&owner, &event_uuid],
            ))?;
            Ok((event_row, deliveries))
        })?;
        let event = row_to_event(&row_json(&event_row))?;
        let mut deliveries = Vec::new();
        for row in &delivery_rows {
            deliveries.push(row_to_delivery(&row_json(row))?.to_public_dict());
        }
        Ok(json!({"event": event.to_dict(), "deliveries": deliveries}))
    }

    fn list_deliveries(
        &mut self,
        project_alias: &str,
        consumer_name: Option<&str>,
        status: Option<&str>,
        after_sequence: i64,
        after_consumer: Option<&str>,
        limit: i64,
    ) -> Result<Value, JenkinsStoreError> {
        validate_identifier(project_alias, "project_alias")?;
        if !self.config.allowed_projects.contains(project_alias) {
            return Err(JenkinsStoreError::rejected(403, "denied"));
        }
        validate_int_range(
            after_sequence,
            0,
            forge_ci_common::events::MAX_SEQUENCE,
            "after_sequence",
        )?;
        if let Some(after_consumer) = after_consumer {
            validate_identifier(after_consumer, "after_consumer")?;
            if after_sequence == 0 {
                return Err(JenkinsStoreError::Value(
                    "after_consumer requires after_sequence >= 1".to_string(),
                ));
            }
        }
        validate_int_range(limit, 1, DELIVERIES_MAX_LIMIT, "limit")?;
        let mut builder = SqlBuilder::default();
        let p_owner = builder.param(SqlValue::Text(self.config.owner.clone()));
        let p_project = builder.param(SqlValue::Text(project_alias.to_string()));
        let mut clauses = vec![
            format!("owner_id = {p_owner}"),
            format!("project_alias = {p_project}"),
        ];
        if let Some(after_consumer) = after_consumer {
            let p_seq = builder.param(SqlValue::Int(after_sequence));
            let p_consumer = builder.param(SqlValue::Text(after_consumer.to_string()));
            clauses.push(format!(
                "(event_sequence, consumer_name) > ({p_seq}, {p_consumer})"
            ));
        } else {
            let p_seq = builder.param(SqlValue::Int(after_sequence));
            clauses.push(format!("event_sequence > {p_seq}"));
        }
        if let Some(consumer_name) = consumer_name {
            validate_identifier(consumer_name, "consumer_name")?;
            let param = builder.param(SqlValue::Text(consumer_name.to_string()));
            clauses.push(format!("consumer_name = {param}"));
        }
        if let Some(status) = status {
            if !VALID_DELIVERY_STATUSES.contains(&status) {
                return Err(JenkinsStoreError::rejected(400, "invalid_request"));
            }
            let param = builder.param(SqlValue::Text(status.to_string()));
            clauses.push(format!("status = {param}"));
        }
        let p_limit = builder.param(SqlValue::Int(limit + 1));
        let sql = format!(
            "SELECT to_jsonb(d) AS j FROM forge_agent.jenkins_event_deliveries d \
             WHERE {} ORDER BY event_sequence ASC, consumer_name ASC LIMIT {p_limit}",
            clauses.join(" AND ")
        );
        let params = bind(&builder.params);
        let rows = self
            .transactions
            .run(|tx| db(tx.query_rows(&sql, &params)))?;
        let has_more = rows.len() as i64 > limit;
        let mut deliveries = Vec::new();
        for row in rows.iter().take(limit as usize) {
            deliveries.push(row_to_delivery(&row_json(row))?.to_public_dict());
        }
        let (next_seq, next_consumer) = if let Some(last) = deliveries.last() {
            (
                last["event_sequence"].clone(),
                last["consumer_name"].clone(),
            )
        } else if after_sequence > 0 {
            (
                json!(after_sequence),
                after_consumer
                    .map(|name| json!(name))
                    .unwrap_or(Value::Null),
            )
        } else {
            (Value::Null, Value::Null)
        };
        Ok(json!({
            "project_alias": project_alias,
            "deliveries": deliveries,
            "has_more": has_more,
            "next_after_sequence": next_seq,
            "next_after_consumer": next_consumer,
        }))
    }

    fn claim_next(
        &mut self,
        consumer_names: &[String],
        worker_id: &str,
        lease_seconds: Option<i64>,
    ) -> Result<Option<(JenkinsEventRecord, JenkinsDeliveryRecord)>, JenkinsStoreError> {
        if consumer_names.is_empty() {
            return Ok(None);
        }
        let effective_lease = lease_seconds.unwrap_or(self.config.lease_seconds);
        validate_int_range(effective_lease, 5, 600, "lease_seconds")?;
        validate_identifier(worker_id, "worker_id")?;
        let mut builder = SqlBuilder::default();
        let scope = delivery_scope(&self.config, Some(consumer_names), &mut builder)?;
        let params = bind(&builder.params);
        let owner = self.config.owner.clone();
        self.transactions.run(|tx| {
            db(tx.execute_count(
                &format!(
                    "WITH exhausted AS (\
                        SELECT d.delivery_row_id \
                        FROM forge_agent.jenkins_event_deliveries d \
                        JOIN forge_agent.jenkins_events e \
                          ON (e.owner_id, e.project_alias, e.event_id, e.sequence) \
                           = (d.owner_id, d.project_alias, d.event_id, d.event_sequence) \
                        WHERE {scope} \
                          AND d.status = 'leased' \
                          AND d.lease_expires_at <= clock_timestamp() \
                          AND d.attempt_count >= d.max_attempts \
                        ORDER BY d.event_sequence ASC, d.delivery_row_id ASC \
                        FOR UPDATE OF d SKIP LOCKED \
                        LIMIT 32) \
                     UPDATE forge_agent.jenkins_event_deliveries d \
                     SET status = 'dead_lettered', worker_id = NULL, lease_token = NULL, \
                         lease_expires_at = NULL, \
                         last_error = COALESCE(d.last_error, 'lease_expired_max_attempts_exhausted'), \
                         updated_at = clock_timestamp() \
                     FROM exhausted \
                     WHERE d.delivery_row_id = exhausted.delivery_row_id"
                ),
                &params,
            ))?;
            let candidates = db(tx.query_rows(
                &format!(
                    "SELECT d.delivery_row_id AS row_id \
                     FROM forge_agent.jenkins_event_deliveries d \
                     JOIN forge_agent.jenkins_events e \
                       ON (e.owner_id, e.project_alias, e.event_id, e.sequence) \
                        = (d.owner_id, d.project_alias, d.event_id, d.event_sequence) \
                     WHERE {scope} \
                       AND ((d.status = 'pending' AND d.next_attempt_at <= clock_timestamp()) \
                         OR (d.status = 'failed' AND d.attempt_count < d.max_attempts \
                             AND d.next_attempt_at <= clock_timestamp()) \
                         OR (d.status = 'leased' AND d.attempt_count < d.max_attempts \
                             AND d.lease_expires_at <= clock_timestamp())) \
                     ORDER BY d.next_attempt_at ASC, d.event_sequence ASC, d.delivery_row_id ASC \
                     LIMIT 1 \
                     FOR UPDATE OF d SKIP LOCKED"
                ),
                &params,
            ))?;
            let Some(candidate) = candidates.first() else {
                return Ok(None);
            };
            let row_id: Uuid = candidate.get("row_id");
            let token = Uuid::new_v4();
            db(tx.execute_count(
                "UPDATE forge_agent.jenkins_event_deliveries \
                 SET status = 'leased', attempt_count = attempt_count + 1, \
                     worker_id = $1, lease_token = $2, \
                     lease_expires_at = clock_timestamp() + make_interval(secs => $3::bigint::double precision), \
                     updated_at = clock_timestamp() \
                 WHERE delivery_row_id = $4",
                &[&worker_id, &token, &effective_lease, &row_id],
            ))?;
            let updated = db(tx.query_rows(
                "SELECT to_jsonb(d) AS j FROM forge_agent.jenkins_event_deliveries d \
                 WHERE delivery_row_id = $1",
                &[&row_id],
            ))?;
            let delivery_json = row_json(
                updated
                    .first()
                    .ok_or_else(|| JenkinsStoreError::Unavailable("claim update returned no row".into()))?,
            );
            let delivery = row_to_delivery(&delivery_json)?;
            let event_uuid = Uuid::parse_str(&delivery.event_id)
                .map_err(|_| JenkinsStoreError::Unavailable("stored event_id is not a uuid".into()))?;
            let events = db(tx.query_rows(
                "SELECT to_jsonb(e) AS j FROM forge_agent.jenkins_events e \
                 WHERE owner_id = $1 AND event_id = $2",
                &[&owner, &event_uuid],
            ))?;
            let event_json = row_json(
                events
                    .first()
                    .ok_or_else(|| JenkinsStoreError::Unavailable("claimed event row missing".into()))?,
            );
            let event = row_to_event(&event_json)?;
            Ok(Some((event, delivery)))
        })
    }

    fn renew_lease(
        &mut self,
        delivery_row_id: &str,
        lease_token: &str,
        lease_seconds: Option<i64>,
    ) -> Result<bool, JenkinsStoreError> {
        let effective_lease = lease_seconds.unwrap_or(self.config.lease_seconds);
        validate_int_range(effective_lease, 5, 600, "lease_seconds")?;
        let row_uuid = Uuid::parse_str(delivery_row_id)
            .map_err(|_| JenkinsStoreError::Value("Invalid delivery_row_id".to_string()))?;
        let token_uuid = Uuid::parse_str(lease_token)
            .map_err(|_| JenkinsStoreError::Value("Invalid lease_token".to_string()))?;
        let mut builder = SqlBuilder::default();
        let p_lease = builder.param(SqlValue::Int(effective_lease));
        let p_owner = builder.param(SqlValue::Text(self.config.owner.clone()));
        let p_row = builder.param(SqlValue::Text(row_uuid.to_string()));
        let p_token = builder.param(SqlValue::Text(token_uuid.to_string()));
        let scope = delivery_scope(&self.config, None, &mut builder)?;
        let sql = format!(
            "UPDATE forge_agent.jenkins_event_deliveries d \
             SET lease_expires_at = clock_timestamp() + make_interval(secs => {p_lease}::bigint::double precision), \
                 updated_at = clock_timestamp() \
             WHERE owner_id = {p_owner} \
               AND delivery_row_id = {p_row}::text::uuid \
               AND status = 'leased' \
               AND lease_token = {p_token}::text::uuid \
               AND lease_expires_at > clock_timestamp() \
               AND EXISTS(SELECT FROM forge_agent.jenkins_events e \
                 WHERE (e.owner_id, e.project_alias, e.event_id, e.sequence) \
                     = (d.owner_id, d.project_alias, d.event_id, d.event_sequence) AND {scope}) \
             RETURNING delivery_row_id"
        );
        let params = bind(&builder.params);
        let rows = self
            .transactions
            .run(|tx| db(tx.query_rows(&sql, &params)))?;
        Ok(!rows.is_empty())
    }

    fn complete_delivery(
        &mut self,
        delivery_row_id: &str,
        lease_token: &str,
        receipt_digest: &str,
    ) -> Result<bool, JenkinsStoreError> {
        validate_sha256(receipt_digest, "receipt_digest")?;
        let row_uuid = Uuid::parse_str(delivery_row_id)
            .map_err(|_| JenkinsStoreError::Value("Invalid delivery_row_id".to_string()))?;
        let token_uuid = Uuid::parse_str(lease_token)
            .map_err(|_| JenkinsStoreError::Value("Invalid lease_token".to_string()))?;
        let mut builder = SqlBuilder::default();
        let p_receipt = builder.param(SqlValue::Text(receipt_digest.to_string()));
        let p_owner = builder.param(SqlValue::Text(self.config.owner.clone()));
        let p_row = builder.param(SqlValue::Text(row_uuid.to_string()));
        let p_token = builder.param(SqlValue::Text(token_uuid.to_string()));
        let scope = delivery_scope(&self.config, None, &mut builder)?;
        let sql = format!(
            "UPDATE forge_agent.jenkins_event_deliveries d \
             SET status = 'consumed', worker_id = NULL, lease_token = NULL, \
                 lease_expires_at = NULL, receipt_digest = {p_receipt}, \
                 consumed_at = clock_timestamp(), updated_at = clock_timestamp() \
             WHERE owner_id = {p_owner} \
               AND delivery_row_id = {p_row}::text::uuid \
               AND status = 'leased' \
               AND lease_token = {p_token}::text::uuid \
               AND lease_expires_at > clock_timestamp() \
               AND EXISTS(SELECT FROM forge_agent.jenkins_events e \
                 WHERE (e.owner_id, e.project_alias, e.event_id, e.sequence) \
                     = (d.owner_id, d.project_alias, d.event_id, d.event_sequence) AND {scope}) \
             RETURNING delivery_row_id"
        );
        let params = bind(&builder.params);
        let rows = self
            .transactions
            .run(|tx| db(tx.query_rows(&sql, &params)))?;
        Ok(!rows.is_empty())
    }

    fn fail_delivery(
        &mut self,
        delivery_row_id: &str,
        lease_token: &str,
        error_message: &str,
        retryable: bool,
        backoff_seconds: Option<i64>,
        max_backoff_seconds: Option<i64>,
    ) -> Result<Option<String>, JenkinsStoreError> {
        let sanitized = forge_ci_common::events::sanitize_error_message(error_message);
        let base_backoff = backoff_seconds.unwrap_or(self.config.backoff_seconds);
        let cap_backoff = max_backoff_seconds.unwrap_or(self.config.max_backoff_seconds);
        let row_uuid = Uuid::parse_str(delivery_row_id)
            .map_err(|_| JenkinsStoreError::Value("Invalid delivery_row_id".to_string()))?;
        let token_uuid = Uuid::parse_str(lease_token)
            .map_err(|_| JenkinsStoreError::Value("Invalid lease_token".to_string()))?;
        let mut builder = SqlBuilder::default();
        let p_owner = builder.param(SqlValue::Text(self.config.owner.clone()));
        let p_row = builder.param(SqlValue::Text(row_uuid.to_string()));
        let p_token = builder.param(SqlValue::Text(token_uuid.to_string()));
        let scope = delivery_scope(&self.config, None, &mut builder)?;
        let select_sql = format!(
            "SELECT attempt_count, max_attempts \
             FROM forge_agent.jenkins_event_deliveries d \
             WHERE owner_id = {p_owner} \
               AND delivery_row_id = {p_row}::text::uuid \
               AND status = 'leased' \
               AND lease_token = {p_token}::text::uuid \
               AND lease_expires_at > clock_timestamp() \
               AND EXISTS(SELECT FROM forge_agent.jenkins_events e \
                 WHERE (e.owner_id, e.project_alias, e.event_id, e.sequence) \
                     = (d.owner_id, d.project_alias, d.event_id, d.event_sequence) AND {scope}) \
             FOR UPDATE OF d"
        );
        let params = bind(&builder.params);
        self.transactions.run(|tx| {
            let rows = db(tx.query_rows(&select_sql, &params))?;
            let Some(row) = rows.first() else {
                return Ok(None);
            };
            let attempt_count = i64::from(row.get::<_, i32>("attempt_count"));
            let max_attempts = i64::from(row.get::<_, i32>("max_attempts"));
            if retryable && attempt_count < max_attempts {
                let exponent = (attempt_count - 1).clamp(0, 40);
                let delay =
                    ((base_backoff as i128) * (1i128 << exponent)).min(cap_backoff as i128) as i64;
                db(tx.execute_count(
                    "UPDATE forge_agent.jenkins_event_deliveries \
                     SET status = 'failed', worker_id = NULL, lease_token = NULL, \
                         lease_expires_at = NULL, \
                         next_attempt_at = clock_timestamp() + make_interval(secs => $1::bigint::double precision), \
                         last_error = $2, updated_at = clock_timestamp() \
                     WHERE delivery_row_id = $3",
                    &[&delay, &sanitized, &row_uuid],
                ))?;
                return Ok(Some("failed".to_string()));
            }
            db(tx.execute_count(
                "UPDATE forge_agent.jenkins_event_deliveries \
                 SET status = 'dead_lettered', worker_id = NULL, lease_token = NULL, \
                     lease_expires_at = NULL, last_error = $1, \
                     updated_at = clock_timestamp() \
                 WHERE delivery_row_id = $2",
                &[&sanitized, &row_uuid],
            ))?;
            Ok(Some("dead_lettered".to_string()))
        })
    }

    fn upsert_observation(
        &mut self,
        event: &JenkinsEventRecord,
    ) -> Result<Value, JenkinsStoreError> {
        if event.owner_id != self.config.owner {
            return Err(JenkinsStoreError::rejected(403, "denied"));
        }
        self.require_admitted(
            &event.project_alias,
            &event.jenkins_instance,
            &event.job_name,
            event.build_url.as_deref(),
        )?;
        let obs_key = event.observation_key();
        let event_uuid = Uuid::parse_str(&event.event_id)
            .map_err(|_| JenkinsStoreError::Value("Invalid event_id".to_string()))?;
        let build_number = event
            .build_number
            .map(|value| pg_int4(value, "build_number"))
            .transpose()?;
        let duration_ms = event
            .duration_ms
            .map(|value| pg_int4(value, "duration_ms"))
            .transpose()?;
        let occurred_at = pg_timestamp(&event.occurred_at)?;
        let input = ci_observations::ObservationWrite {
            owner: &self.config.owner,
            key: &obs_key,
            event_id: event_uuid,
            event,
            build_number,
            duration_ms,
            occurred_at,
        };
        let applied = self
            .transactions
            .run(|tx| ci_observations::upsert(tx, &input))?;
        Ok(json!({ "observation_key": obs_key, "applied": applied }))
    }

    fn get_observation(
        &mut self,
        project_alias: &str,
        jenkins_instance: &str,
        job_name: &str,
        observation_key: &str,
    ) -> Result<Option<Value>, JenkinsStoreError> {
        if !self.config.allowed_projects.contains(project_alias)
            || self.config.instance_origin(jenkins_instance).is_none()
            || !self.config.is_job_allowed(project_alias, job_name)
        {
            return Err(JenkinsStoreError::rejected(403, "denied"));
        }
        let stored = self.transactions.run(|tx| {
            ci_observations::get(
                tx,
                &self.config.owner,
                project_alias,
                jenkins_instance,
                job_name,
                observation_key,
            )
        })?;
        let Some(stored) = stored else {
            return Ok(None);
        };
        Ok(Some(json!({
            "project_alias": stored["project_alias"],
            "jenkins_instance": stored["jenkins_instance"],
            "job_name": stored["job_name"],
            "observation_key": stored["observation_key"],
            "build_number": stored["build_number"],
            "queue_id": stored["queue_id"],
            "last_event_id": stored["last_event_id"],
            "last_event_sequence": stored["last_event_sequence"],
            "last_event_kind": stored["last_event_kind"],
            "commit_sha": stored["commit_sha"],
            "branch": stored["branch"],
            "build_result": stored["build_result"],
            "stage_name": stored["stage_name"],
            "stage_status": stored["stage_status"],
            "duration_ms": stored["duration_ms"],
            "build_url": stored["build_url"],
            "summary": stored["summary"],
            "occurred_at": iso_utc(&stored["occurred_at"]),
            "updated_at": iso_utc(&stored["updated_at"]),
        })))
    }

    fn listen(&mut self) -> Result<Box<dyn JenkinsListener>, JenkinsStoreError> {
        Ok(Box::new(PgCiEventListener::subscribe(
            self.notifications.as_ref(),
        )?))
    }
}

#[cfg(test)]
#[path = "tests/ci_event_store_offline.rs"]
mod offline_tests;
