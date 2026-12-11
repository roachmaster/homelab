//! Release-Candidate PostgreSQL test driver (`DbTestDriver`).
//!
//! Owns role-scoped `PgSession` factories over the embedded `/run/postgresql` sidecar,
//! verifies migration catalog / ACL / RLS boundaries, drives inbound `WorkApiService`
//! commands, pumps dual `PgKernelOutbox` + `PgOutbox` and `consume_advisory` turns,
//! exercises `PgKernelStore`, and verifies Slice 2 single-transaction dual-write parity.

use crate::boot::delivery_advisory::{consume_advisory, AdvisoryPull};
use crate::boot::rc_db_audit;
use crate::boot::rc_kernel_verifier::{self, DualOutboxReceipt, KernelLineageSnapshot};
use crate::boot::runner_composition::create_work_service;
use crate::jetstream_outbox::{PgDeliveryAlerts, PgOutbox};
use crate::{AdvertisedProfile, AdvertisedProject, PgConfig, PgKernelOutbox, PgSession, WorkerApi};
use forge_core::io_client::IoClient;
use forge_work::event_delivery::{
    DeliveryError, DeliveryEvent, OutboxRelay, OutboxRequest, OutboxResponse, PublishReceipt,
};
use forge_work::work_api::{decode, WorkApiService, WorkCommand, WorkDestination};
use forge_work::work_config::{parse_work_config, WorkApiConfig};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;
use uuid::Uuid;

pub const MANAGED_RUNTIME_ROLES: [&str; 6] = [
    "forge_agent",
    "forge_coding_worker",
    "forge_coding_reconciler",
    "forge_event_relay",
    "forge_pg_proxy",
    "forge_gpu_worker",
];

pub const EXPECTED_KERNEL_TABLES: [&str; 7] = [
    "artifacts",
    "capability_grants",
    "frozen_policies",
    "orchestrations",
    "outbox",
    "principals",
    "sub_events",
];

/// Validated Unix-socket target for the embedded Release-Candidate PostgreSQL 16 sidecar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RcSmokeTarget {
    pub socket_dir: String,
    pub port: u16,
    pub dbname: String,
    pub owner: String,
}

impl RcSmokeTarget {
    pub fn from_map(vars: &BTreeMap<String, String>) -> Result<Option<Self>, String> {
        let enabled = vars
            .get("FORGE_RC_SMOKE")
            .map(String::as_str)
            .unwrap_or("0");
        match enabled {
            "" | "0" | "false" => return Ok(None),
            "1" | "true" => {}
            other => {
                return Err(format!(
                    "FORGE_RC_SMOKE must be 0 or 1 (received `{other}`)"
                ));
            }
        }

        let socket_dir = vars
            .get("FORGE_RC_PG_HOST")
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                "FORGE_RC_SMOKE=1 requires FORGE_RC_PG_HOST pointing to the Unix socket directory"
                    .to_string()
            })?;
        if !socket_dir.starts_with('/') {
            return Err(format!(
                "FORGE_RC_PG_HOST (`{socket_dir}`) must be an absolute Unix socket directory path"
            ));
        }

        let port = match vars.get("FORGE_RC_PG_PORT").map(|s| s.trim()) {
            None | Some("") => 5432,
            Some(raw) => raw
                .parse::<u16>()
                .ok()
                .filter(|p| *p > 0)
                .ok_or_else(|| format!("invalid FORGE_RC_PG_PORT `{raw}`"))?,
        };

        let dbname = vars
            .get("FORGE_RC_PG_DBNAME")
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .unwrap_or("forge_agent")
            .to_string();

        let owner = vars
            .get("FORGE_RC_OWNER")
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .unwrap_or("rc-smoke-mission-control")
            .to_string();

        Ok(Some(Self {
            socket_dir: socket_dir.to_string(),
            port,
            dbname,
            owner,
        }))
    }

    pub fn from_env_fail_closed() -> Option<Self> {
        let keys = [
            "FORGE_RC_SMOKE",
            "FORGE_RC_PG_HOST",
            "FORGE_RC_PG_PORT",
            "FORGE_RC_PG_DBNAME",
            "FORGE_RC_OWNER",
        ];
        let mut map = BTreeMap::new();
        for key in keys {
            if let Ok(val) = std::env::var(key) {
                map.insert(key.to_string(), val);
            }
        }
        Self::from_map(&map).unwrap_or_else(|err| panic!("RC smoke configuration error: {err}"))
    }

    pub fn with_owner(&self, owner: impl Into<String>) -> Self {
        Self {
            owner: owner.into(),
            ..self.clone()
        }
    }

    pub fn role_config(&self, user: &str) -> PgConfig {
        self.role_config_for_owner(user, &self.owner)
    }

    pub fn role_config_for_owner(&self, user: &str, owner: &str) -> PgConfig {
        PgConfig {
            host: self.socket_dir.clone(),
            port: self.port,
            dbname: self.dbname.clone(),
            user: user.to_string(),
            password: None,
            owner: owner.to_string(),
            connect_timeout: Duration::from_secs(5),
            statement_timeout: Duration::from_secs(15),
        }
    }
}

/// Summary of verified SQL catalog, role admission, ACL, and RLS invariants.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CatalogAuditReport {
    pub max_migration_version: i32,
    pub forge_agent_base_tables: i64,
    pub forge_kernel_tables: usize,
    pub admitted_roles: Vec<String>,
}

/// Admitted task identity returned by `DbTestDriver::submit_task`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AdmittedTask {
    pub task_id: Uuid,
    pub status: String,
    pub revision: i64,
    pub http_status: u16,
}

/// Authoritative PostgreSQL state snapshot for a task across coding, outbox, and alert tables.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaskDbSnapshot {
    pub task_id: Uuid,
    pub status: String,
    pub revision: i64,
    pub attempt_count: i64,
    pub event_count: usize,
    pub published_outbox_sequences: Vec<i64>,
    pub delivery_alerts: i64,
    pub publication_rows: i64,
}

pub fn default_rc_work_config(owner: &str) -> WorkApiConfig {
    parse_work_config(&json!({
        "owner": owner,
        "allowed_projects": ["homelab"],
        "allowed_modes": ["plan", "review", "implement"],
        "profiles": {
            "grok-primary": {
                "backend": "grok",
                "model": "fixture",
                "resource_profile": "forge-coding-v10",
                "branch": "feature/grok",
                "execution_enabled": true
            },
            "codex-primary": {
                "backend": "codex",
                "model": "gpt-5",
                "resource_profile": "forge-coding-v10",
                "branch": "feature/codex",
                "execution_enabled": true
            },
            "muse-primary": {
                "backend": "codex",
                "model": "gpt-5",
                "resource_profile": "forge-coding-v10",
                "branch": "feature/muse",
                "execution_enabled": true
            }
        }
    }))
    .expect("valid RC WorkApiConfig")
}

struct OutboxRef<'a>(&'a PgOutbox);

impl IoClient for OutboxRef<'_> {
    type Request = OutboxRequest;
    type Response = OutboxResponse;
    type Error = DeliveryError;

    fn execute(&self, request: OutboxRequest) -> Result<OutboxResponse, DeliveryError> {
        self.0.execute(request)
    }
}

struct KernelOutboxRef<'a>(&'a PgKernelOutbox);

impl IoClient for KernelOutboxRef<'_> {
    type Request = OutboxRequest;
    type Response = OutboxResponse;
    type Error = DeliveryError;

    fn execute(&self, request: OutboxRequest) -> Result<OutboxResponse, DeliveryError> {
        self.0.execute(request)
    }
}

struct PublisherRef<'a, P>(&'a P);

impl<P> IoClient for PublisherRef<'_, P>
where
    P: IoClient<Request = DeliveryEvent, Response = PublishReceipt, Error = DeliveryError>,
{
    type Request = DeliveryEvent;
    type Response = PublishReceipt;
    type Error = DeliveryError;

    fn execute(&self, event: DeliveryEvent) -> Result<PublishReceipt, DeliveryError> {
        self.0.execute(event)
    }
}

struct NoopPublisher;

impl IoClient for NoopPublisher {
    type Request = DeliveryEvent;
    type Response = PublishReceipt;
    type Error = DeliveryError;

    fn execute(&self, _: DeliveryEvent) -> Result<PublishReceipt, DeliveryError> {
        Err(DeliveryError::Contract("prune-only relay invoked publish"))
    }
}

/// Role-scoped database driver for RC integration scenarios.
pub struct DbTestDriver {
    target: RcSmokeTarget,
    work_config: WorkApiConfig,
    work_service: Arc<WorkApiService>,
    kernel_outbox: PgKernelOutbox,
    task_outbox: PgOutbox,
    workspace_outbox: PgOutbox,
    /// Stops the workflow thread that owns native review/resume control.
    workflow_stop: Arc<AtomicBool>,
    workflow_thread: Option<JoinHandle<()>>,
}

impl DbTestDriver {
    /// Connect fail-closed to `target`, enroll `target.owner` in `jetstream_relay_owners`,
    /// and construct the inbound `WorkApiService` and dual (`PgKernelOutbox` + `PgOutbox`) relays.
    pub fn connect(target: RcSmokeTarget) -> Result<Self, String> {
        let mut admin = PgSession::connect(target.role_config("postgres"))
            .map_err(|e| format!("connect postgres over `{}`: {e}", target.socket_dir))?;
        let owner = target.owner.clone();
        admin
            .execute_count(
                "INSERT INTO forge_agent.jetstream_relay_owners (owner_id) \
                 VALUES ($1) ON CONFLICT DO NOTHING",
                &[&owner],
            )
            .map_err(|e| format!("enroll jetstream_relay_owners for `{owner}`: {e}"))?;

        let work_config = default_rc_work_config(&owner);
        let runner = create_work_service(&work_config, &target.role_config("forge_agent"))
            .map_err(|e| format!("build WorkApiService: {e:?}"))?;
        let relay_pg = target.role_config("forge_event_relay");
        // Review and resume go through the workflow thread. Dropping its
        // receiver makes every decision `workflow thread unavailable`.
        let workflow_stop = Arc::new(AtomicBool::new(false));
        let workflow_thread = runner
            .workflow_thread
            .spawn(Arc::clone(&runner.service), Arc::clone(&workflow_stop));
        Ok(Self {
            target,
            work_config,
            work_service: runner.service,
            kernel_outbox: PgKernelOutbox::new(relay_pg.clone()),
            task_outbox: PgOutbox::new(relay_pg.clone()),
            workspace_outbox: PgOutbox::new(relay_pg).workspace_wakeups(),
            workflow_stop,
            workflow_thread: Some(workflow_thread),
        })
    }

    fn stop_workflow_thread(&mut self) {
        self.workflow_stop.store(true, Ordering::SeqCst);
        if let Some(handle) = self.workflow_thread.take() {
            let _ = handle.join();
        }
    }

    /// Fence `forge_agent.jetstream_relay_owners` exclusively to `self.owner()` during
    /// serialized multi-test runs so cross-tenant unpumped outbox rows cannot interleave.
    pub fn isolate_relay_owner(&self) -> Result<(), String> {
        let mut admin =
            PgSession::connect(self.target.role_config("postgres")).map_err(|e| e.to_string())?;
        let owner = self.owner();
        admin
            .in_tx(|tx| {
                tx.execute_count(
                    "DELETE FROM forge_agent.jetstream_relay_owners WHERE owner_id <> $1",
                    &[&owner],
                )?;
                tx.execute_count(
                    "INSERT INTO forge_agent.jetstream_relay_owners (owner_id) \
                     VALUES ($1) ON CONFLICT DO NOTHING",
                    &[&owner],
                )?;
                Ok(())
            })
            .map_err(|e| e.to_string())
    }

    pub fn target(&self) -> &RcSmokeTarget {
        &self.target
    }

    pub fn owner(&self) -> &str {
        &self.target.owner
    }

    pub fn work_config(&self) -> &WorkApiConfig {
        &self.work_config
    }

    /// Audit migration ledger (`0001..0083+`), schema admission across all 6 managed roles,
    /// append-only ACL fences, and cross-tenant / cross-boundary Row-Level Security.
    pub fn verify_catalog_acls_and_rls(&self) -> Result<CatalogAuditReport, String> {
        rc_db_audit::verify_catalog_acls_and_rls(&self.target)
    }

    pub fn grant_worker(&self, profile: &str, modes: &[&str]) -> Result<(), String> {
        let mut admin =
            PgSession::connect(self.target.role_config("postgres")).map_err(|e| e.to_string())?;
        let worker_role = "forge_coding_worker";
        let owner = self.owner();
        let project = "homelab";
        admin
            .in_tx(|tx| {
                for mode in modes {
                    tx.execute_count(
                        "INSERT INTO forge_agent.coding_worker_grants \
                         (worker_role, owner_id, project_alias, agent_profile, mode) \
                         VALUES ($1, $2, $3, $4, $5) ON CONFLICT DO NOTHING",
                        &[&worker_role, &owner, &project, &profile, mode],
                    )?;
                }
                Ok(())
            })
            .map_err(|e| e.to_string())
    }

    pub fn advertise_worker(
        &self,
        worker_id: &str,
        incarnation: Uuid,
        profile: &str,
        base_revision: &str,
    ) -> Result<(), String> {
        let profile_cfg = self
            .work_config
            .profile(profile)
            .ok_or_else(|| format!("unknown profile `{profile}`"))?;
        let digest = self
            .work_config
            .resolve_recipe(profile, "implement")
            .and_then(|r| r.policy_digest)
            .ok_or_else(|| format!("missing policy_digest for `{profile}`"))?;
        // `advertise` replaces the single readiness document. A smoke worker
        // serves several profiles, so each call resubmits the profiles already
        // recorded plus this one. Production workers send their full set themselves.
        let owner = self.owner().to_string();
        let mut admin =
            PgSession::connect(self.target.role_config("postgres")).map_err(|e| e.to_string())?;
        let existing: Option<Value> = admin
            .call_scalar(
                "SELECT profiles FROM forge_agent.coding_worker_readiness \
                  WHERE worker_role = 'forge_coding_worker' AND owner_id = $1 AND worker_id = $2",
                &[&owner, &worker_id],
            )
            .map_err(|e| e.to_string())?;
        let mut advertised = Vec::new();
        if let Some(rows) = existing.and_then(|value| value.as_array().cloned()) {
            for row in rows {
                let Some(alias) = row.get("alias").and_then(Value::as_str) else {
                    continue;
                };
                if alias == profile {
                    continue;
                }
                let Some(backend) = row.get("backend").and_then(Value::as_str) else {
                    continue;
                };
                let Some(model) = row.get("model").and_then(Value::as_str) else {
                    continue;
                };
                let modes = row
                    .get("modes")
                    .and_then(Value::as_array)
                    .map(|modes| {
                        modes
                            .iter()
                            .filter_map(Value::as_str)
                            .map(str::to_string)
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default();
                advertised.push(AdvertisedProfile {
                    alias: alias.to_string(),
                    backend: backend.to_string(),
                    model: model.to_string(),
                    modes,
                });
            }
        }
        advertised.push(AdvertisedProfile {
            alias: profile.to_string(),
            backend: profile_cfg.backend.clone(),
            model: profile_cfg.model.clone(),
            modes: vec!["plan".into(), "implement".into(), "review".into()],
        });
        let session = PgSession::connect(self.target.role_config("forge_coding_worker"))
            .map_err(|e| e.to_string())?;
        let mut api = WorkerApi::new(session);
        api.advertise(
            worker_id,
            incarnation,
            &[AdvertisedProject {
                alias: "homelab".into(),
                base_revision: Some(base_revision.to_string()),
            }],
            &advertised,
            &digest,
        )
        .map_err(|e| e.to_string())
    }

    pub fn submit_task(
        &self,
        mode: &str,
        profile: &str,
        base_revision: &str,
        idempotency_key: &str,
        auto_repair: bool,
    ) -> Result<AdmittedTask, String> {
        let req_id = format!("req-{idempotency_key}");
        let body = json!({
            "kind": "work_submit",
            "request_id": req_id,
            "project_alias": "homelab",
            "base_revision": base_revision,
            "mode": mode,
            "agent_profile": profile,
            "prompt": format!("Execute RC smoke {mode} task for {idempotency_key}"),
            "acceptance_criteria": "Deterministic driver and consumer-double verification",
            "idempotency_key": idempotency_key,
            "auto_repair": auto_repair
        });
        let cmd = decode(WorkDestination::Submit, &req_id, &body)
            .map_err(|e| format!("decode submit: {e:?}"))?;
        let (code, reply) = self
            .work_service
            .dispatch(WorkDestination::Submit, &req_id, cmd, None)
            .map_err(|e| format!("dispatch submit: {e:?}"))?;
        let task_id = reply["event"]["task_id"]
            .as_str()
            .and_then(|s| Uuid::parse_str(s).ok())
            .ok_or_else(|| format!("missing task_id in {reply}"))?;
        let status = reply["event"]["status"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        let revision = reply["event"]["revision"].as_i64().unwrap_or(1);
        Ok(AdmittedTask {
            task_id,
            status,
            revision,
            http_status: code,
        })
    }

    pub fn decide_review_repair(
        &self,
        task_id: Uuid,
        expected_revision: i64,
        review_id: Uuid,
        profile: &str,
        idempotency_key: &str,
        finding: Value,
    ) -> Result<Uuid, String> {
        let req_id = format!("req-{idempotency_key}");
        let cmd = decode(
            WorkDestination::ReviewDecide,
            &req_id,
            &json!({
                "kind": "work_review_decide",
                "request_id": req_id,
                "project_alias": "homelab",
                "task_id": task_id.to_string(),
                "expected_revision": expected_revision,
                "idempotency_key": idempotency_key,
                "note": "Schedule repair attempt from RC consumer double finding",
                "review_id": review_id.to_string(),
                "decision": "repair",
                "agent_profile": profile,
                "findings": [finding]
            }),
        )
        .map_err(|e| format!("decode review repair: {e:?}"))?;
        let (_, reply) = self
            .work_service
            .dispatch(WorkDestination::ReviewDecide, &req_id, cmd, None)
            .map_err(|e| format!("dispatch review repair: {e:?}"))?;
        reply["event"]["repair_task_id"]
            .as_str()
            .and_then(|s| Uuid::parse_str(s).ok())
            .ok_or_else(|| format!("missing repair_task_id in {reply}"))
    }

    pub fn decide_review_approve(
        &self,
        task_id: Uuid,
        expected_revision: i64,
        review_id: Uuid,
        profile: &str,
        idempotency_key: &str,
    ) -> Result<i64, String> {
        let req_id = format!("req-{idempotency_key}");
        // Approval must name every open finding carried on the review ledger.
        let mut admin =
            PgSession::connect(self.target.role_config("postgres")).map_err(|e| e.to_string())?;
        let verified: Value = admin
            .call_scalar(
                "SELECT coalesce(jsonb_agg(DISTINCT f->>'finding_id'), '[]'::jsonb) \
                   FROM forge_agent.coding_reviews r \
                   CROSS JOIN LATERAL jsonb_array_elements(coalesce(r.findings, '[]'::jsonb)) AS f \
                  WHERE r.review_id = $1 \
                    AND coalesce(f->>'status', 'open') = 'open' \
                    AND f->>'finding_id' IS NOT NULL",
                &[&review_id],
            )
            .map_err(|e| format!("load open findings for approve: {e}"))?
            .unwrap_or_else(|| json!([]));
        let cmd = decode(
            WorkDestination::ReviewDecide,
            &req_id,
            &json!({
                "kind": "work_review_decide",
                "request_id": req_id,
                "project_alias": "homelab",
                "task_id": task_id.to_string(),
                "expected_revision": expected_revision,
                "idempotency_key": idempotency_key,
                "note": "Approved after clean consumer-double review",
                "review_id": review_id.to_string(),
                "decision": "approve",
                "agent_profile": profile,
                "findings": [],
                "verified_finding_ids": verified
            }),
        )
        .map_err(|e| format!("decode review approve: {e:?}"))?;
        let (_, reply) = self
            .work_service
            .dispatch(WorkDestination::ReviewDecide, &req_id, cmd, None)
            .map_err(|e| format!("dispatch review approve: {e:?}"))?;
        Ok(reply["event"]["revision"]
            .as_i64()
            .unwrap_or(expected_revision + 1))
    }

    /// Issue `ReviewDecision::RetryInfrastructure`, appending a successor review row and
    /// spawning a second `LifecycleKind::PeerReview` child orchestration under `task_id`.
    pub fn decide_review_retry_infra(
        &self,
        task_id: Uuid,
        expected_revision: i64,
        review_id: Uuid,
        profile: &str,
        idempotency_key: &str,
    ) -> Result<Uuid, String> {
        let req_id = format!("req-{idempotency_key}");
        let cmd = decode(
            WorkDestination::ReviewDecide,
            &req_id,
            &json!({
                "kind": "work_review_decide",
                "request_id": req_id,
                "project_alias": "homelab",
                "task_id": task_id.to_string(),
                "expected_revision": expected_revision,
                "idempotency_key": idempotency_key,
                "note": "Retry peer review after transient infrastructure handoff",
                "review_id": review_id.to_string(),
                "decision": "retry_infrastructure",
                "agent_profile": profile,
                "findings": []
            }),
        )
        .map_err(|e| format!("decode review retry_infrastructure: {e:?}"))?;
        let (_, reply) = self
            .work_service
            .dispatch(WorkDestination::ReviewDecide, &req_id, cmd, None)
            .map_err(|e| format!("dispatch review retry_infrastructure: {e:?}"))?;
        reply["event"]["review_id"]
            .as_str()
            .and_then(|s| Uuid::parse_str(s).ok())
            .ok_or_else(|| format!("missing successor review_id in {reply}"))
    }

    /// Issue `ReviewDecision::Escalate`, transitioning the parent `CodingTask` orchestration
    /// to `OrchestrationStatus::Escalated`.
    pub fn decide_review_escalate(
        &self,
        task_id: Uuid,
        expected_revision: i64,
        review_id: Uuid,
        profile: &str,
        idempotency_key: &str,
    ) -> Result<i64, String> {
        let req_id = format!("req-{idempotency_key}");
        let cmd = decode(
            WorkDestination::ReviewDecide,
            &req_id,
            &json!({
                "kind": "work_review_decide",
                "request_id": req_id,
                "project_alias": "homelab",
                "task_id": task_id.to_string(),
                "expected_revision": expected_revision,
                "idempotency_key": idempotency_key,
                "note": "Escalate task to operator handoff after review verdict",
                "review_id": review_id.to_string(),
                "decision": "escalate",
                "agent_profile": profile,
                "findings": []
            }),
        )
        .map_err(|e| format!("decode review escalate: {e:?}"))?;
        let (_, reply) = self
            .work_service
            .dispatch(WorkDestination::ReviewDecide, &req_id, cmd, None)
            .map_err(|e| format!("dispatch review escalate: {e:?}"))?;
        Ok(reply["event"]["revision"]
            .as_i64()
            .unwrap_or(expected_revision + 1))
    }

    pub fn cancel_task(
        &self,
        task_id: Uuid,
        expected_revision: i64,
        idempotency_key: &str,
    ) -> Result<String, String> {
        let req_id = format!("req-{idempotency_key}");
        let cmd = decode(
            WorkDestination::Cancel,
            &req_id,
            &json!({
                "kind": "work_cancel",
                "request_id": req_id,
                "project_alias": "homelab",
                "task_id": task_id.to_string(),
                "expected_revision": expected_revision,
                "idempotency_key": idempotency_key
            }),
        )
        .map_err(|e| format!("decode cancel: {e:?}"))?;
        let (_, reply) = self
            .work_service
            .dispatch(WorkDestination::Cancel, &req_id, cmd, None)
            .map_err(|e| format!("dispatch cancel: {e:?}"))?;
        Ok(reply["event"]["status"]
            .as_str()
            .unwrap_or_default()
            .to_string())
    }

    pub fn read_attempt_result(&self, task_id: Uuid, attempt_id: Uuid) -> Result<String, String> {
        let (_, reply) = self
            .work_service
            .dispatch(
                WorkDestination::Result,
                "rc-read-result",
                WorkCommand::Result {
                    project_alias: "homelab".into(),
                    task_id,
                    attempt_id,
                    cursor: None,
                    limit_bytes: 8192,
                },
                None,
            )
            .map_err(|e| format!("read attempt result: {e:?}"))?;
        Ok(reply["event"]["content"]
            .as_str()
            .unwrap_or_default()
            .to_string())
    }

    /// Insert a `post_merge_verifications` row so the DB trigger updates
    /// `workspace_main_target` and queues a `forge.workspaces.wake` outbox notification.
    pub fn seed_post_merge_workspace_wakeup(
        &self,
        root_task_id: Uuid,
        merge_commit: &str,
    ) -> Result<(), String> {
        let mut admin =
            PgSession::connect(self.target.role_config("postgres")).map_err(|e| e.to_string())?;
        let owner = self.owner();
        let tree_sha = "f".repeat(40);
        admin
            .execute_count(
                "INSERT INTO forge_agent.post_merge_verifications \
                 (owner_id, project_alias, source_kind, workflow_id, source_action_id, \
                  root_task_id, merge_commit, merge_tree, merge_receipt) \
                 VALUES ($1, 'homelab', 'native', gen_random_uuid(), gen_random_uuid(), \
                         $2, $3, $4, '{}'::jsonb)",
                &[&owner, &root_task_id, &merge_commit, &tree_sha],
            )
            .map(|_| ())
            .map_err(|e| format!("seed post_merge_verifications: {e}"))
    }

    /// Pump pending legacy `forge_agent.jetstream_outbox` `FORGE_TASKS` wakeups to `publisher`.
    pub fn pump_task_outbox<P>(&self, publisher: P, limit: usize) -> Result<usize, String>
    where
        P: IoClient<Request = DeliveryEvent, Response = PublishReceipt, Error = DeliveryError>,
    {
        let relay = OutboxRelay::new(OutboxRef(&self.task_outbox), publisher);
        relay.run_once(limit).map_err(|e| e.to_string())
    }

    /// Prune confirmed legacy `FORGE_TASKS` outbox rows as `forge_event_relay`.
    pub fn prune_confirmed_task_outbox(&self, limit: usize) -> Result<usize, String> {
        let relay = OutboxRelay::new(OutboxRef(&self.task_outbox), NoopPublisher);
        relay.prune_confirmed(limit).map_err(|e| e.to_string())
    }

    /// Pump pending `forge_kernel.outbox` `FORGE_TASKS` wakeups via `PgKernelOutbox`.
    pub fn pump_kernel_task_outbox<P>(&self, publisher: P, limit: usize) -> Result<usize, String>
    where
        P: IoClient<Request = DeliveryEvent, Response = PublishReceipt, Error = DeliveryError>,
    {
        let relay = OutboxRelay::new(KernelOutboxRef(&self.kernel_outbox), publisher);
        relay.run_once(limit).map_err(|e| e.to_string())
    }

    /// Prune confirmed `forge_kernel.outbox` rows via `PgKernelOutbox`.
    pub fn prune_confirmed_kernel_outbox(&self, limit: usize) -> Result<usize, String> {
        let relay = OutboxRelay::new(KernelOutboxRef(&self.kernel_outbox), NoopPublisher);
        relay.prune_confirmed(limit).map_err(|e| e.to_string())
    }

    /// Pump and prune BOTH `PgKernelOutbox` and `PgOutbox` in `forge-event-relay` order.
    pub fn pump_dual_task_outbox<P>(
        &self,
        publisher: P,
        limit: usize,
    ) -> Result<DualOutboxReceipt, String>
    where
        P: IoClient<Request = DeliveryEvent, Response = PublishReceipt, Error = DeliveryError>,
    {
        let kernel_published = self.pump_kernel_task_outbox(PublisherRef(&publisher), limit)?;
        let legacy_published = self.pump_task_outbox(PublisherRef(&publisher), limit)?;
        let kernel_pruned = self.prune_confirmed_kernel_outbox(limit)?;
        let legacy_pruned = self.prune_confirmed_task_outbox(limit)?;
        Ok(DualOutboxReceipt {
            kernel_published,
            legacy_published,
            kernel_pruned,
            legacy_pruned,
        })
    }

    /// Pump pending `FORGE_WORKSPACES` merge wakeups to `publisher` and confirm receipts in DB.
    pub fn pump_workspace_outbox<P>(&self, publisher: P, limit: usize) -> Result<usize, String>
    where
        P: IoClient<Request = DeliveryEvent, Response = PublishReceipt, Error = DeliveryError>,
    {
        let relay = OutboxRelay::new(OutboxRef(&self.workspace_outbox), publisher);
        relay.run_once(limit).map_err(|e| e.to_string())
    }

    /// Pull at most one `max_deliver` advisory and commit it into `task_delivery_alerts`.
    pub fn pump_delivery_advisory<A: AdvisoryPull>(&self, pull: &A) -> Result<(), String> {
        let alerts = PgDeliveryAlerts(PgOutbox::new(self.target.role_config("forge_event_relay")));
        consume_advisory(pull, &alerts).map_err(|e| e.to_string())
    }

    /// Read an authoritative cross-table DB snapshot for `task_id`.
    pub fn inspect_task(&self, task_id: Uuid) -> Result<TaskDbSnapshot, String> {
        let (_, opened) = self
            .work_service
            .dispatch(
                WorkDestination::Get,
                "rc-inspect-get",
                WorkCommand::Get {
                    project_alias: "homelab".into(),
                    task_id,
                },
                Some(1),
            )
            .map_err(|e| format!("inspect Get: {e:?}"))?;
        let status = opened["event"]["task"]["status"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        let revision = opened["event"]["task"]["revision"].as_i64().unwrap_or(0);

        let (_, events_reply) = self
            .work_service
            .dispatch(
                WorkDestination::Events,
                "rc-inspect-events",
                WorkCommand::Events {
                    project_alias: "homelab".into(),
                    task_id,
                    after_sequence: 0,
                    limit: 100,
                },
                None,
            )
            .map_err(|e| format!("inspect Events: {e:?}"))?;
        let event_count = events_reply["event"]["events"]
            .as_array()
            .map(Vec::len)
            .unwrap_or(0);

        let mut admin =
            PgSession::connect(self.target.role_config("postgres")).map_err(|e| e.to_string())?;
        let owner = self.owner();
        let attempt_count: i64 = admin
            .call_scalar(
                "SELECT count(*) FROM forge_agent.coding_attempts \
                 WHERE owner_id = $1 AND task_id = $2",
                &[&owner, &task_id],
            )
            .map_err(|e| e.to_string())?
            .unwrap_or(0);

        let outbox_rows = admin
            .query_rows(
                "SELECT o.stream_sequence FROM forge_agent.jetstream_outbox o \
                 JOIN forge_agent.coding_events e ON e.event_id = o.event_id \
                 WHERE e.owner_id = $1 AND e.task_id = $2 AND o.published_at IS NOT NULL \
                 ORDER BY o.stream_sequence ASC",
                &[&owner, &task_id],
            )
            .map_err(|e| e.to_string())?;
        let mut published_outbox_sequences = Vec::with_capacity(outbox_rows.len());
        for row in &outbox_rows {
            let seq: Option<i64> = row.try_get("stream_sequence").map_err(|e| e.to_string())?;
            if let Some(s) = seq {
                published_outbox_sequences.push(s);
            }
        }

        let delivery_alerts: i64 = admin
            .call_scalar(
                "SELECT count(*) FROM forge_agent.task_delivery_alerts a \
                 JOIN forge_agent.coding_events e ON e.event_id = a.event_id \
                 WHERE a.owner_id = $1 AND e.task_id = $2",
                &[&owner, &task_id],
            )
            .map_err(|e| e.to_string())?
            .unwrap_or(0);

        let publication_rows: i64 = admin
            .call_scalar(
                "SELECT count(*) FROM forge_agent.coding_publications \
                 WHERE owner_id = $1 AND task_id = $2",
                &[&owner, &task_id],
            )
            .map_err(|e| e.to_string())?
            .unwrap_or(0);

        Ok(TaskDbSnapshot {
            task_id,
            status,
            revision,
            attempt_count,
            event_count,
            published_outbox_sequences,
            delivery_alerts,
            publication_rows,
        })
    }

    /// The coding event a duplicate task wakeup must name. A fresh id is not a dispatch.
    pub fn task_event_id(&self, task_id: Uuid, sequence: i64) -> Result<Uuid, String> {
        let mut admin =
            PgSession::connect(self.target.role_config("postgres")).map_err(|e| e.to_string())?;
        let owner = self.owner();
        admin
            .call_scalar(
                "SELECT event_id FROM forge_agent.coding_events \
                 WHERE owner_id = $1 AND task_id = $2 AND sequence = $3",
                &[&owner, &task_id, &sequence],
            )
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("coding event sequence {sequence} missing for {task_id}"))
    }

    /// Load parent `CodingTask`, child `PeerReview` timelines, and verified artifact digests.
    pub fn inspect_kernel_lineage(&self, task_id: Uuid) -> Result<KernelLineageSnapshot, String> {
        rc_kernel_verifier::inspect_kernel_lineage(&self.target, task_id)
    }

    /// Assert 1-to-1 status, child-review, frozen-policy, and artifact parity across
    /// `forge_agent` and `forge_kernel` for `task_id`.
    pub fn assert_dual_write_parity(&self, task_id: Uuid) -> Result<KernelLineageSnapshot, String> {
        let legacy = self.inspect_task(task_id)?;
        rc_kernel_verifier::assert_dual_write_parity(&self.target, &legacy)
    }

    /// Exercise `forge_kernel` (`0083`/`0084`) end-to-end `ReleasePromotion` FSM and outbox saga.
    pub fn run_kernel_release_promotion_saga(&self) -> Result<(), String> {
        rc_db_audit::run_kernel_release_promotion_saga(&self.target)
    }
}

impl Drop for DbTestDriver {
    fn drop(&mut self) {
        self.stop_workflow_thread();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn db_test_driver_fails_closed_on_missing_socket_without_skipping() {
        let target = RcSmokeTarget {
            socket_dir: format!("/tmp/forge-rc-missing-{}", Uuid::new_v4().simple()),
            port: 5432,
            dbname: "forge_agent".into(),
            owner: "rc-offline-unit".into(),
        };
        let scoped = target.with_owner("rc-offline-scoped");
        assert_eq!(scoped.owner, "rc-offline-scoped");
        assert!(DbTestDriver::connect(scoped).is_err());
    }
}
