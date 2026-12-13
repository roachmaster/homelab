//! In-memory PostgreSQL role-aware transaction double for Stage-1 evidence authority tests.

use super::stage1_evidence::{
    APPEND_STAGE1_EVIDENCE_SQL, LOAD_FROZEN_POLICY_SQL,
    RESOLVE_STAGE1_EVIDENCE_FOR_ORCHESTRATION_SQL, RESOLVE_STAGE1_EVIDENCE_SQL,
};
use crate::error::AdapterError;
use crate::io_client::{
    DatabaseRow, FixtureColumn, Statement, StatementClient, StatementResult, TransactionBody,
    TransactionClient, TransactionMode,
};
use crate::tx::Tx;
use chrono::{DateTime, Utc};
use forge_work::kernel::{
    is_excluded_shared_db_role, parse_frozen_feature_merge_policy, STAGE1_VERIFY_CAPABILITY,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use tokio_postgres::types::Type;
use uuid::Uuid;

#[derive(Clone)]
pub(super) struct FakeOrch {
    pub(super) correlation_id: Uuid,
    pub(super) owner_id: String,
    pub(super) project_alias: String,
    pub(super) visibility_boundary: String,
    pub(super) current_stage: String,
    pub(super) status: String,
    pub(super) version: i64,
    pub(super) last_seq: i64,
    pub(super) policy_digest: Option<String>,
    pub(super) created_at: DateTime<Utc>,
}

#[derive(Clone)]
pub(super) struct FakeSubEvent {
    sub_event_id: Uuid,
    correlation_id: Uuid,
    seq: i64,
    node_kind: String,
    actor_id: String,
    idempotency_key: String,
    artifact_sha256: Option<String>,
}

#[derive(Clone)]
pub(super) struct FakeAttestation {
    sub_event_id: Uuid,
    correlation_id: Uuid,
    seq: i64,
    owner_id: String,
    project_alias: String,
    locator: String,
    artifact_sha256: String,
    policy_digest: String,
    policy_version: String,
    evidence_rule: String,
    suite: String,
    execution_profile: String,
    candidate_tree_sha: String,
    authenticated_db_role: String,
    authenticated_principal: String,
}

#[derive(Clone)]
pub(super) struct FakeWorkItem {
    pub(super) owner_id: String,
    pub(super) project_alias: String,
    pub(super) owner_agent: String,
    pub(super) candidate_tree_sha: String,
    pub(super) correlation_id: Uuid,
    pub(super) policy_digest: String,
}

#[derive(Clone, Default)]
pub(super) struct FakeDbState {
    pub(super) frozen_policies: BTreeMap<String, (String, Value)>,
    pub(super) principals: BTreeMap<String, (String, bool)>,
    pub(super) grants: Vec<(String, String, String, String, bool)>, // (principal, owner, project, cap, revoked)
    pub(super) session_bindings: BTreeMap<String, (String, String, bool)>, // db_role -> (principal, owner, active)
    pub(super) orchestrations: BTreeMap<Uuid, FakeOrch>,
    pub(super) artifacts: BTreeMap<String, Vec<u8>>,
    pub(super) sub_events: Vec<FakeSubEvent>,
    pub(super) attestations: Vec<FakeAttestation>,
    pub(super) work_items: BTreeMap<Uuid, FakeWorkItem>,
}

pub(super) struct SharedFakeDb {
    pub(super) state: Mutex<FakeDbState>,
    pub(super) executed_sql: Mutex<Vec<(String, String)>>,
    pub(super) committed: Mutex<usize>,
    pub(super) rolled_back: Mutex<usize>,
}

impl SharedFakeDb {
    pub(super) fn new() -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(FakeDbState::default()),
            executed_sql: Mutex::new(Vec::new()),
            committed: Mutex::new(0),
            rolled_back: Mutex::new(0),
        })
    }

    pub(super) fn as_role(self: &Arc<Self>, session_user: &str) -> Arc<RoleTxClient> {
        Arc::new(RoleTxClient {
            session_user: session_user.to_string(),
            db: Arc::clone(self),
        })
    }
}

pub(super) struct RoleTxClient {
    session_user: String,
    db: Arc<SharedFakeDb>,
}

struct RoleTxHandle {
    session_user: String,
    db: Arc<SharedFakeDb>,
    working: FakeDbState,
    rls_owner: Option<String>,
    rls_boundary: Option<String>,
}

fn parse_str(dbg: &str) -> String {
    let trimmed = dbg.trim();
    if let Some(inner) = trimmed.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
        return inner.replace("\\\"", "\"");
    }
    trimmed.to_string()
}

fn parse_opt_str(dbg: &str) -> Option<String> {
    let trimmed = dbg.trim();
    if trimmed == "None" {
        return None;
    }
    trimmed
        .strip_prefix("Some(")
        .and_then(|s| s.strip_suffix(')'))
        .map(parse_str)
}

fn parse_uuid(dbg: &str) -> Uuid {
    Uuid::parse_str(dbg.trim().trim_matches('"')).expect("valid uuid param")
}

fn parse_i64(dbg: &str) -> i64 {
    dbg.trim().parse::<i64>().expect("valid i64 param")
}

fn parse_bytes(dbg: &str) -> Vec<u8> {
    let inner = dbg
        .trim()
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .expect("byte slice debug repr");
    if inner.trim().is_empty() {
        return Vec::new();
    }
    inner
        .split(',')
        .map(|part| part.trim().parse::<u8>().expect("u8 byte"))
        .collect()
}

fn sql_err(state: &str, msg: impl Into<String>) -> AdapterError {
    AdapterError::Sql {
        state: Some(state.to_string()),
        message: msg.into(),
    }
}

impl RoleTxHandle {
    fn head_row(o: &FakeOrch) -> DatabaseRow {
        let none_uuid: Option<Uuid> = None;
        let none_str: Option<String> = None;
        let none_ts: Option<DateTime<Utc>> = None;
        let kind = "ci_gate".to_string();
        let queue: Option<String> = Some("ci.stage1".to_string());
        let overview = json!({});
        DatabaseRow::fixture(vec![
            FixtureColumn::new("correlation_id", Type::UUID, &o.correlation_id),
            FixtureColumn::new("parent_correlation_id", Type::UUID, &none_uuid),
            FixtureColumn::new("owner_id", Type::TEXT, &o.owner_id),
            FixtureColumn::new("project_alias", Type::TEXT, &o.project_alias),
            FixtureColumn::new("lifecycle_kind", Type::TEXT, &kind),
            FixtureColumn::new("visibility_boundary", Type::TEXT, &o.visibility_boundary),
            FixtureColumn::new("current_stage", Type::TEXT, &o.current_stage),
            FixtureColumn::new("status", Type::TEXT, &o.status),
            FixtureColumn::new("assigned_queue", Type::TEXT, &queue),
            FixtureColumn::new("lease_holder", Type::TEXT, &none_str),
            FixtureColumn::new("lease_token", Type::UUID, &none_uuid),
            FixtureColumn::new("lease_expires_at", Type::TIMESTAMPTZ, &none_ts),
            FixtureColumn::new("version", Type::INT8, &o.version),
            FixtureColumn::new("last_seq", Type::INT8, &o.last_seq),
            FixtureColumn::new("policy_digest", Type::TEXT, &o.policy_digest),
            FixtureColumn::new("overview", Type::JSONB, &overview),
            FixtureColumn::new("created_at", Type::TIMESTAMPTZ, &o.created_at),
            FixtureColumn::new("updated_at", Type::TIMESTAMPTZ, &o.created_at),
            FixtureColumn::new("completed_at", Type::TIMESTAMPTZ, &none_ts),
        ])
    }
}

impl StatementClient for RoleTxHandle {
    fn execute(&mut self, stmt: Statement<'_>) -> Result<StatementResult, AdapterError> {
        let params: Vec<String> = stmt.parameters.iter().map(|p| format!("{p:?}")).collect();
        self.db
            .executed_sql
            .lock()
            .unwrap()
            .push((self.session_user.clone(), stmt.sql.to_string()));

        if stmt.sql.contains("set_config('forge.kernel_owner'") {
            self.rls_owner = Some(parse_str(&params[0]));
            self.rls_boundary = Some(parse_str(&params[1]));
            return Ok(StatementResult::Affected(1));
        }

        if stmt.sql == LOAD_FROZEN_POLICY_SQL {
            let digest = parse_str(&params[0]);
            if let Some((kind, spec)) = self.working.frozen_policies.get(&digest) {
                return Ok(StatementResult::Rows(vec![DatabaseRow::fixture(vec![
                    FixtureColumn::new("policy_kind", Type::TEXT, kind),
                    FixtureColumn::new("spec", Type::JSONB, spec),
                ])]));
            }
            return Ok(StatementResult::Rows(Vec::new()));
        }

        if stmt
            .sql
            .starts_with("SELECT correlation_id, parent_correlation_id")
            && stmt
                .sql
                .contains("FROM forge_kernel.orchestrations WHERE correlation_id = $1")
        {
            let corr = parse_uuid(&params[0]);
            if let Some(o) = self.working.orchestrations.get(&corr) {
                if self.rls_owner.as_deref() == Some(o.owner_id.as_str()) {
                    return Ok(StatementResult::Rows(vec![Self::head_row(o)]));
                }
            }
            return Ok(StatementResult::Rows(Vec::new()));
        }

        if stmt.sql.contains("FROM forge_kernel.principals p")
            && stmt.sql.contains("JOIN forge_kernel.capability_grants g")
        {
            let actor = parse_str(&params[0]);
            let owner = parse_str(&params[1]);
            let project = parse_str(&params[2]);
            let cap = parse_opt_str(&params[3]);
            let ok = self
                .working
                .principals
                .get(&actor)
                .is_some_and(|(p_owner, active)| p_owner == &owner && *active)
                && self.working.grants.iter().any(|(p, o, proj, c, revoked)| {
                    p == &actor
                        && o == &owner
                        && proj == &project
                        && !revoked
                        && cap.as_deref().is_none_or(|req| req == c)
                });
            return if ok {
                Ok(StatementResult::Rows(vec![DatabaseRow::fixture(vec![
                    FixtureColumn::new("ok", Type::INT4, &1i32),
                ])]))
            } else {
                Ok(StatementResult::Rows(Vec::new()))
            };
        }

        if stmt.sql == APPEND_STAGE1_EVIDENCE_SQL {
            let owner = self
                .rls_owner
                .clone()
                .ok_or_else(|| sql_err("42501", "missing forge.kernel_owner"))?;
            if is_excluded_shared_db_role(&self.session_user) {
                return Err(sql_err(
                    "42501",
                    format!(
                        "permission denied for function append_stage1_evidence (role {})",
                        self.session_user
                    ),
                ));
            }
            let (bound_principal, bound_owner, active) = self
                .working
                .session_bindings
                .get(&self.session_user)
                .cloned()
                .ok_or_else(|| {
                    sql_err(
                        "42501",
                        format!(
                            "role {} is not bound in principal_session_bindings",
                            self.session_user
                        ),
                    )
                })?;
            if !active || bound_owner != owner {
                return Err(sql_err("42501", "inactive or out-of-scope session binding"));
            }

            let corr_id = parse_uuid(&params[0]);
            let expected_version = parse_i64(&params[1]);
            let expected_last_seq = parse_i64(&params[2]);
            let sub_event_id = parse_uuid(&params[3]);
            let claimed_actor = parse_opt_str(&params[5]);
            let idempotency_key = parse_str(&params[6]);
            let locator = parse_str(&params[9]);
            let evidence_rule = parse_str(&params[10]);
            let suite = parse_str(&params[11]);
            let execution_profile = parse_str(&params[12]);
            let policy_version = parse_str(&params[13]);
            let candidate_tree_sha = parse_str(&params[14]);
            let artifact_sha256 = parse_str(&params[15]);
            let body = parse_bytes(&params[17]);

            if format!("{:x}", Sha256::digest(&body)) != artifact_sha256 {
                return Err(sql_err("22023", "artifact digest mismatch"));
            }
            if let Some(claimed) = claimed_actor {
                if claimed != bound_principal {
                    return Err(sql_err(
                        "42501",
                        format!(
                            "supplied actor_id {claimed} does not match authenticated principal {bound_principal}"
                        ),
                    ));
                }
            }
            let orch = self
                .working
                .orchestrations
                .get(&corr_id)
                .filter(|o| o.owner_id == owner)
                .cloned()
                .ok_or_else(|| sql_err("42501", "orchestration not visible"))?;
            let policy_digest = orch
                .policy_digest
                .clone()
                .ok_or_else(|| sql_err("42501", "missing frozen policy_digest"))?;

            let has_principal = self
                .working
                .principals
                .get(&bound_principal)
                .is_some_and(|(o, a)| o == &orch.owner_id && *a);
            let has_grant = self
                .working
                .grants
                .iter()
                .any(|(p, o, proj, cap, revoked)| {
                    p == &bound_principal
                        && o == &orch.owner_id
                        && proj == &orch.project_alias
                        && cap == STAGE1_VERIFY_CAPABILITY
                        && !revoked
                });
            if !has_principal || !has_grant {
                return Err(sql_err("42501", "missing active ci.verify.execute grant"));
            }

            let (policy_kind, spec) = self
                .working
                .frozen_policies
                .get(&policy_digest)
                .ok_or_else(|| sql_err("42501", "frozen policy missing"))?;
            let policy = parse_frozen_feature_merge_policy(policy_kind, spec)
                .map_err(|_| sql_err("42501", "invalid frozen policy"))?;
            let rule = match evidence_rule.as_str() {
                "unit_test_run" => &policy.unit_test_run,
                "component_test_report" => &policy.component_test_report,
                _ => return Err(sql_err("22023", "invalid evidence_rule")),
            };
            if policy.version != policy_version
                || rule.verifier != bound_principal
                || rule.suite != suite
                || rule.execution_profile != execution_profile
            {
                return Err(sql_err(
                    "42501",
                    format!(
                        "authenticated principal {bound_principal} not entitled under frozen policy"
                    ),
                ));
            }

            let replayed = self.working.sub_events.iter().any(|se| {
                se.sub_event_id == sub_event_id
                    || (se.correlation_id == corr_id && se.idempotency_key == idempotency_key)
            }) || self.working.attestations.iter().any(|att| {
                att.owner_id == orch.owner_id
                    && att.project_alias == orch.project_alias
                    && att.locator == locator
                    && att.artifact_sha256 == artifact_sha256
            });
            if replayed {
                return Err(sql_err("23505", "replayed Stage-1 evidence sub-event"));
            }
            if orch.version != expected_version || orch.last_seq != expected_last_seq {
                return Err(sql_err("40001", "stale CAS version/seq"));
            }

            let next_version = orch.version + 1;
            let next_seq = orch.last_seq + 1;
            self.working
                .artifacts
                .entry(artifact_sha256.clone())
                .or_insert(body);
            let head = self.working.orchestrations.get_mut(&corr_id).unwrap();
            head.version = next_version;
            head.last_seq = next_seq;
            self.working.sub_events.push(FakeSubEvent {
                sub_event_id,
                correlation_id: corr_id,
                seq: next_seq,
                node_kind: "stage1.evidence".into(),
                actor_id: bound_principal.clone(),
                idempotency_key,
                artifact_sha256: Some(artifact_sha256.clone()),
            });
            self.working.attestations.push(FakeAttestation {
                sub_event_id,
                correlation_id: corr_id,
                seq: next_seq,
                owner_id: orch.owner_id,
                project_alias: orch.project_alias,
                locator,
                artifact_sha256,
                policy_digest: policy_digest.clone(),
                policy_version,
                evidence_rule,
                suite,
                execution_profile,
                candidate_tree_sha,
                authenticated_db_role: self.session_user.clone(),
                authenticated_principal: bound_principal.clone(),
            });
            return Ok(StatementResult::Rows(vec![DatabaseRow::fixture(vec![
                FixtureColumn::new("next_version", Type::INT8, &next_version),
                FixtureColumn::new("next_seq", Type::INT8, &next_seq),
                FixtureColumn::new("verifier_principal", Type::TEXT, &bound_principal),
                FixtureColumn::new("verifier_db_role", Type::TEXT, &self.session_user),
                FixtureColumn::new("frozen_policy_digest", Type::TEXT, &policy_digest),
            ])]));
        }

        if stmt.sql == RESOLVE_STAGE1_EVIDENCE_SQL
            || stmt.sql == RESOLVE_STAGE1_EVIDENCE_FOR_ORCHESTRATION_SQL
        {
            let is_work_item = stmt.sql == RESOLVE_STAGE1_EVIDENCE_SQL;
            let owner = parse_str(&params[0]);
            let project = parse_str(&params[1]);
            let (corr_id, required_policy, tree, locator, sha) = if is_work_item {
                let work_item_id = parse_uuid(&params[2]);
                let agent = parse_str(&params[3]);
                let tree = parse_str(&params[4]);
                let locator = parse_str(&params[5]);
                let sha = parse_str(&params[6]);
                let Some(wi) = self.working.work_items.get(&work_item_id) else {
                    return Ok(StatementResult::Rows(Vec::new()));
                };
                if wi.owner_id != owner
                    || wi.project_alias != project
                    || wi.owner_agent != agent
                    || wi.candidate_tree_sha != tree
                {
                    return Ok(StatementResult::Rows(Vec::new()));
                }
                (
                    wi.correlation_id,
                    Some(wi.policy_digest.clone()),
                    tree,
                    locator,
                    sha,
                )
            } else {
                (
                    parse_uuid(&params[2]),
                    None,
                    parse_str(&params[3]),
                    parse_str(&params[4]),
                    parse_str(&params[5]),
                )
            };

            let Some(att) = self.working.attestations.iter().find(|a| {
                a.owner_id == owner
                    && a.project_alias == project
                    && a.correlation_id == corr_id
                    && a.candidate_tree_sha == tree
                    && a.locator == locator
                    && a.artifact_sha256 == sha
                    && required_policy
                        .as_deref()
                        .is_none_or(|d| a.policy_digest == d)
            }) else {
                return Ok(StatementResult::Rows(Vec::new()));
            };

            let binding_ok = self
                .working
                .session_bindings
                .get(&att.authenticated_db_role)
                .is_some_and(|(p, o, active)| {
                    p == &att.authenticated_principal && o == &att.owner_id && *active
                });
            let grant_ok = self
                .working
                .grants
                .iter()
                .any(|(p, o, proj, cap, revoked)| {
                    p == &att.authenticated_principal
                        && o == &att.owner_id
                        && proj == &att.project_alias
                        && cap == STAGE1_VERIFY_CAPABILITY
                        && !revoked
                });
            let sub_ok = self.working.sub_events.iter().any(|se| {
                se.sub_event_id == att.sub_event_id
                    && se.seq == att.seq
                    && se.node_kind == "stage1.evidence"
                    && se.actor_id == att.authenticated_principal
                    && se.artifact_sha256.as_deref() == Some(att.artifact_sha256.as_str())
            });
            let Some((kind, spec)) = self.working.frozen_policies.get(&att.policy_digest) else {
                return Ok(StatementResult::Rows(Vec::new()));
            };
            let Ok(policy) = parse_frozen_feature_merge_policy(kind, spec) else {
                return Ok(StatementResult::Rows(Vec::new()));
            };
            let rule = match att.evidence_rule.as_str() {
                "unit_test_run" => &policy.unit_test_run,
                "component_test_report" => &policy.component_test_report,
                _ => return Ok(StatementResult::Rows(Vec::new())),
            };
            let policy_ok = policy.version == att.policy_version
                && rule.verifier == att.authenticated_principal
                && rule.suite == att.suite
                && rule.execution_profile == att.execution_profile;
            let Some(body) = self.working.artifacts.get(&att.artifact_sha256) else {
                return Ok(StatementResult::Rows(Vec::new()));
            };
            if !binding_ok || !grant_ok || !sub_ok || !policy_ok {
                return Ok(StatementResult::Rows(Vec::new()));
            }
            return Ok(StatementResult::Rows(vec![DatabaseRow::fixture(vec![
                FixtureColumn::new(
                    "authenticated_verifier",
                    Type::TEXT,
                    &att.authenticated_principal,
                ),
                FixtureColumn::new(
                    "authenticated_db_role",
                    Type::TEXT,
                    &att.authenticated_db_role,
                ),
                FixtureColumn::new("policy_digest", Type::TEXT, &att.policy_digest),
                FixtureColumn::new("policy_version", Type::TEXT, &att.policy_version),
                FixtureColumn::new("evidence_rule", Type::TEXT, &att.evidence_rule),
                FixtureColumn::new("suite", Type::TEXT, &att.suite),
                FixtureColumn::new("execution_profile", Type::TEXT, &att.execution_profile),
                FixtureColumn::new("sub_event_id", Type::UUID, &att.sub_event_id),
                FixtureColumn::new("correlation_id", Type::UUID, &att.correlation_id),
                FixtureColumn::new("body", Type::BYTEA, body),
            ])]));
        }

        if stmt.sql.contains("FROM forge_kernel.sub_events")
            && stmt.sql.contains("idempotency_key = $2")
        {
            return Ok(StatementResult::Rows(Vec::new()));
        }

        if stmt.sql.starts_with("UPDATE forge_kernel.orchestrations") {
            let corr_id = parse_uuid(&params[11]);
            if let Some(orch) = self.working.orchestrations.get_mut(&corr_id) {
                orch.version += 1;
                orch.last_seq += 1;
                return Ok(StatementResult::Affected(1));
            }
            return Ok(StatementResult::Affected(0));
        }

        if stmt.sql.starts_with("INSERT INTO forge_kernel.sub_events") {
            let corr_id = parse_uuid(&params[0]);
            let seq = parse_i64(&params[1]);
            let sub_event_id = parse_uuid(&params[2]);
            let node_kind = parse_str(&params[4]);
            let actor_id = parse_str(&params[6]);
            let idempotency_key = parse_str(&params[7]);
            self.working.sub_events.push(FakeSubEvent {
                sub_event_id,
                correlation_id: corr_id,
                seq,
                node_kind,
                actor_id,
                idempotency_key,
                artifact_sha256: None,
            });
            return Ok(StatementResult::Affected(1));
        }

        panic!(
            "unexpected SQL in stage1_evidence_tests double: {}",
            stmt.sql
        );
    }
}

impl TransactionClient for RoleTxClient {
    fn execute(
        &self,
        _mode: TransactionMode,
        body: &mut TransactionBody<'_>,
    ) -> Result<(), AdapterError> {
        let snapshot = self.db.state.lock().unwrap().clone();
        let mut handle = RoleTxHandle {
            session_user: self.session_user.clone(),
            db: Arc::clone(&self.db),
            working: snapshot,
            rls_owner: None,
            rls_boundary: None,
        };
        let outcome = {
            let mut tx = Tx::new(&mut handle);
            body(&mut tx)
        };
        match outcome {
            Ok(()) => {
                *self.db.state.lock().unwrap() = handle.working;
                *self.db.committed.lock().unwrap() += 1;
                Ok(())
            }
            Err(err) => {
                *self.db.rolled_back.lock().unwrap() += 1;
                Err(err)
            }
        }
    }
}
