//! Target parsing, SQL catalog/ACL/RLS boundary checks, and `forge_kernel` (0083) FSM saga
//! helpers included by `tests/rc_external_sql_and_saga.rs`.

use forge_core::io_client::IoClient;
use forge_postgres::{PgConfig, PgKernelStore, PgSession};
use forge_work::kernel::{
    ArtifactBlob, ClaimSpec, KernelError, KernelStoreRequest, KernelStoreResponse, LifecycleKind,
    NodeRole, OrchestrationStatus, OutboxWakeup, StartOrchestrationCommand, TransitionAction,
    TransitionCommand, UsageMetrics, VisibilityBoundary,
};
use serde_json::json;
use std::collections::BTreeMap;
use std::time::Duration;
use uuid::Uuid;

const MANAGED_RUNTIME_ROLES: [&str; 6] = [
    "forge_agent",
    "forge_coding_worker",
    "forge_coding_reconciler",
    "forge_event_relay",
    "forge_pg_proxy",
    "forge_gpu_worker",
];

const EXPECTED_KERNEL_TABLES: [&str; 7] = [
    "artifacts",
    "capability_grants",
    "frozen_policies",
    "orchestrations",
    "outbox",
    "principals",
    "sub_events",
];

/// Validated Unix-socket target for the Release-Candidate embedded PostgreSQL 16 sidecar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RcSmokeTarget {
    pub(crate) socket_dir: String,
    pub(crate) port: u16,
    pub(crate) dbname: String,
    pub(crate) owner: String,
}

impl RcSmokeTarget {
    pub(crate) fn from_map(vars: &BTreeMap<String, String>) -> Result<Option<Self>, String> {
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

    pub(crate) fn from_env_fail_closed() -> Option<Self> {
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

    pub(crate) fn role_config(&self, user: &str, owner: &str) -> PgConfig {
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

pub(crate) fn run_sql_catalog_acls_and_rls_smoke(target: &RcSmokeTarget) {
    let mut admin = PgSession::connect(target.role_config("postgres", &target.owner))
        .expect("connect to embedded PG16 sidecar as postgres");

    // 1. Verify committed migration ledger (0001..0083), pre-cutover M55 gate, and table counts.
    let max_version: i32 = admin
        .call_scalar(
            "SELECT max(version) FROM forge_agent.schema_migrations",
            &[],
        )
        .expect("query max migration version")
        .expect("non-empty schema_migrations");
    assert!(
        max_version >= 83,
        "expected migration 0083 (fsm_event_kernel) or newer, found {max_version}"
    );

    let cutover_applied = admin
        .call_bool(
            "SELECT EXISTS(SELECT 1 FROM forge_agent.schema_migrations WHERE version = 55)",
            &[],
        )
        .expect("query cutover migration 0055");
    assert!(
        !cutover_applied,
        "apply.sql must leave M55 pg_proxy_cutover unapplied for direct role verification"
    );

    let agent_tables: i64 = admin
        .call_scalar(
            "SELECT count(*) FROM information_schema.tables \
             WHERE table_schema = 'forge_agent' AND table_type = 'BASE TABLE'",
            &[],
        )
        .expect("count forge_agent base tables")
        .unwrap_or(0);
    assert_eq!(
        agent_tables, 67,
        "full migration chain must leave 67 base tables in forge_agent"
    );

    for table in EXPECTED_KERNEL_TABLES {
        let qualified = format!("forge_kernel.{table}");
        let exists = admin
            .call_bool("SELECT to_regclass($1) IS NOT NULL", &[&qualified])
            .expect("check forge_kernel table existence");
        assert!(exists, "missing expected 0083 table {qualified}");
    }

    // 2. Verify schema admission (`forge_schema_api.admit`) across all managed runtime roles.
    for role in MANAGED_RUNTIME_ROLES {
        let mut session = PgSession::connect(target.role_config(role, &target.owner))
            .unwrap_or_else(|e| panic!("connect role {role}: {e}"));
        let current_user = session
            .call_text("SELECT current_user::text", &[])
            .unwrap_or_else(|e| panic!("admitted query for role {role}: {e}"))
            .expect("current_user scalar");
        assert_eq!(current_user, role);
    }

    // 3. Enforce append-only ACLs on `forge_kernel.sub_events` and least-privilege role fences.
    let mut worker_db =
        PgSession::connect(target.role_config("forge_coding_worker", &target.owner))
            .expect("connect forge_coding_worker");
    assert!(
        worker_db
            .execute_count("DELETE FROM forge_kernel.sub_events", &[])
            .is_err(),
        "forge_coding_worker must be denied DELETE on append-only forge_kernel.sub_events"
    );
    assert!(
        worker_db
            .execute_count(
                "UPDATE forge_kernel.artifacts SET media_type = 'text/plain'",
                &[]
            )
            .is_err(),
        "forge_coding_worker must be denied UPDATE on immutable forge_kernel.artifacts"
    );

    let mut relay_db = PgSession::connect(target.role_config("forge_event_relay", &target.owner))
        .expect("connect forge_event_relay");
    assert!(
        relay_db
            .execute_count("DELETE FROM forge_kernel.orchestrations", &[])
            .is_err(),
        "forge_event_relay must be denied write access to forge_kernel.orchestrations"
    );

    // 4. Verify Postgres FORCE ROW LEVEL SECURITY across owners and visibility boundaries.
    let owner_alpha = format!("{}-alpha", target.owner);
    let owner_beta = format!("{}-beta", target.owner);
    let alpha_internal = PgKernelStore::new(
        target.role_config("forge_coding_worker", &owner_alpha),
        VisibilityBoundary::Internal,
    );
    let alpha_external = PgKernelStore::new(
        target.role_config("forge_coding_worker", &owner_alpha),
        VisibilityBoundary::External,
    );
    let beta_internal = PgKernelStore::new(
        target.role_config("forge_coding_worker", &owner_beta),
        VisibilityBoundary::Internal,
    );

    let secret_id = Uuid::new_v4();
    alpha_internal
        .execute(KernelStoreRequest::Start {
            command: StartOrchestrationCommand {
                correlation_id: secret_id,
                parent_correlation_id: None,
                sub_event_id: Uuid::new_v4(),
                owner_id: owner_alpha.clone(),
                project_alias: "homelab".into(),
                lifecycle_kind: LifecycleKind::CiGate,
                visibility_boundary: VisibilityBoundary::Internal,
                initial_stage: "verify".into(),
                initial_queue: Some("ci:verify".into()),
                policy_digest: None,
                overview: json!({"pipeline": "release-candidate"}),
                node_name: "rc_gate_admitted".into(),
                actor_id: "rc-smoke".into(),
                idempotency_key: format!("rls-alpha-{secret_id}"),
                causation_ids: Vec::new(),
                artifact_sha256: None,
                title: "Verify RLS owner and visibility isolation".into(),
                base_revision: Some("d".repeat(40)),
                metadata: BTreeMap::from([("step".into(), "1".into())]),
            },
            artifact: None,
            wakeup: None,
            now_unix_ms: 1_796_900_000_000,
        })
        .expect("commit internal alpha orchestration");

    assert!(
        matches!(
            alpha_external.execute(KernelStoreRequest::LoadTimeline {
                correlation_id: secret_id,
                after_seq: 0,
            }),
            Err(KernelError::NotFound(_))
        ),
        "External boundary must not observe Internal orchestration rows"
    );
    assert!(
        matches!(
            beta_internal.execute(KernelStoreRequest::LoadTimeline {
                correlation_id: secret_id,
                after_seq: 0,
            }),
            Err(KernelError::NotFound(_))
        ),
        "Cross-tenant owner must not observe alpha orchestration rows"
    );
}

pub(crate) fn run_kernel_fsm_saga(worker_pg: &PgConfig, relay_pg: &PgConfig, owner: &str) {
    let store = PgKernelStore::new(worker_pg.clone(), VisibilityBoundary::Internal);
    let relay_store = PgKernelStore::new(relay_pg.clone(), VisibilityBoundary::Internal);
    let corr_id = Uuid::new_v4();
    let t0 = 1_796_910_000_000i64;

    let KernelStoreResponse::Committed(started) = store
        .execute(KernelStoreRequest::Start {
            command: StartOrchestrationCommand {
                correlation_id: corr_id,
                parent_correlation_id: None,
                sub_event_id: Uuid::new_v4(),
                owner_id: owner.to_string(),
                project_alias: "homelab".into(),
                lifecycle_kind: LifecycleKind::ReleasePromotion,
                visibility_boundary: VisibilityBoundary::Internal,
                initial_stage: "rc_smoke".into(),
                initial_queue: Some("rc:smoke".into()),
                policy_digest: None,
                overview: json!({"stage": "release-candidate", "step": 1}),
                node_name: "rc_promotion_started".into(),
                actor_id: "rc-pipeline".into(),
                idempotency_key: format!("rc-kernel-start-{corr_id}"),
                causation_ids: Vec::new(),
                artifact_sha256: None,
                title: "Verify release-candidate SQL and FSM saga".into(),
                base_revision: Some("d".repeat(40)),
                metadata: BTreeMap::from([("pipeline".into(), "release-candidate".into())]),
            },
            artifact: None,
            wakeup: Some(OutboxWakeup {
                stream_name: "FORGE_TASKS".into(),
                subject: "forge.rc.smoke".into(),
                payload: json!({"correlation_id": corr_id.to_string()}),
            }),
            now_unix_ms: t0,
        })
        .expect("start kernel RC promotion saga")
    else {
        panic!("expected Committed");
    };
    assert_eq!(started.head.status, OrchestrationStatus::Queued);
    assert_eq!(started.event.node_role, NodeRole::Starting);

    let lease_token = Uuid::new_v4();
    let KernelStoreResponse::Claimed(Some(claimed)) = store
        .execute(KernelStoreRequest::ClaimNext(ClaimSpec {
            queue: "rc:smoke".into(),
            holder: "rc-smoke-runner".into(),
            lease_token,
            sub_event_id: Uuid::new_v4(),
            node_name: "rc_smoke_claimed".into(),
            idempotency_key: format!("rc-kernel-claim-{corr_id}"),
            lease_ttl_secs: 120,
            now_unix_ms: t0 + 50,
        }))
        .expect("claim kernel RC promotion saga")
    else {
        panic!("expected Claimed(Some)");
    };
    assert_eq!(claimed.head.status, OrchestrationStatus::Leased);

    // Stale CAS version must fail closed with Conflict.
    assert!(matches!(
        store.execute(KernelStoreRequest::Transition {
            correlation_id: corr_id,
            expected_version: 1,
            expected_last_seq: 1,
            command: TransitionCommand {
                sub_event_id: Uuid::new_v4(),
                node_name: "stale_checkpoint".into(),
                actor_id: "rc-smoke-runner".into(),
                idempotency_key: format!("rc-stale-{corr_id}"),
                causation_ids: Vec::new(),
                artifact_sha256: None,
                action: TransitionAction::RecordCheckpoint {
                    lease_token,
                    step_index: 1,
                    summary: "stale version".into(),
                    overview_patch: None,
                },
            },
            artifact: None,
            wakeup: None,
            now_unix_ms: t0 + 100,
        }),
        Err(KernelError::Conflict(_))
    ));

    let report_blob = ArtifactBlob::from_bytes(
        "application/json",
        serde_json::to_vec(&json!({"sql_scripts_verified": true, "migrations": 83})).unwrap(),
    )
    .unwrap();
    let blob_sha = report_blob.sha256.clone();

    let KernelStoreResponse::Committed(done) = store
        .execute(KernelStoreRequest::Transition {
            correlation_id: corr_id,
            expected_version: claimed.head.version,
            expected_last_seq: claimed.head.last_seq,
            command: TransitionCommand {
                sub_event_id: Uuid::new_v4(),
                node_name: "rc_smoke_succeeded".into(),
                actor_id: "rc-smoke-runner".into(),
                idempotency_key: format!("rc-kernel-done-{corr_id}"),
                causation_ids: vec![claimed.event.sub_event_id],
                artifact_sha256: Some(blob_sha.clone()),
                action: TransitionAction::CompleteSucceeded {
                    lease_token: Some(lease_token),
                    final_stage: "rc_smoke".into(),
                    result_revision: Some("d".repeat(40)),
                    summary: "All RC SQL scripts and read/write sagas verified".into(),
                    usage: Some(UsageMetrics {
                        input_tokens: 64,
                        output_tokens: 32,
                        latency_ms: 18,
                        model: "rc-verifier".into(),
                    }),
                },
            },
            artifact: Some(report_blob),
            wakeup: None,
            now_unix_ms: t0 + 200,
        })
        .expect("complete kernel RC promotion saga")
    else {
        panic!("expected terminal Committed");
    };
    assert_eq!(done.head.status, OrchestrationStatus::Succeeded);
    assert_eq!(done.event.node_role, NodeRole::Terminal);

    // Reserve, confirm, and prune kernel outbox as `forge_event_relay`.
    let relay_session = Uuid::new_v4();
    let KernelStoreResponse::OutboxReserved(reserved) = relay_store
        .execute(KernelStoreRequest::ReserveOutbox {
            relay_session,
            limit: 16,
            lease_ttl_secs: 60,
            now_unix_ms: t0 + 250,
        })
        .expect("reserve kernel outbox")
    else {
        panic!("expected OutboxReserved");
    };
    let seqs: Vec<i64> = reserved
        .iter()
        .filter(|r| r.correlation_id == corr_id)
        .map(|r| r.outbox_seq)
        .collect();
    assert_eq!(seqs.len(), 1);
    relay_store
        .execute(KernelStoreRequest::ConfirmOutbox {
            relay_session,
            outbox_seqs: seqs,
            now_unix_ms: t0 + 300,
        })
        .expect("confirm kernel outbox");
    relay_store
        .execute(KernelStoreRequest::PruneOutbox { limit: 16 })
        .expect("prune kernel outbox");

    // Verify full ordered sub-event timeline (Starting -> Stage -> Terminal) and artifact body.
    let KernelStoreResponse::Timeline { head, events } = store
        .execute(KernelStoreRequest::LoadTimeline {
            correlation_id: corr_id,
            after_seq: 0,
        })
        .expect("load kernel timeline")
    else {
        panic!("expected Timeline");
    };
    assert_eq!(head.version, 3);
    assert_eq!(events.len(), 3);
    assert_eq!(events[0].seq, 1);
    assert_eq!(events[1].seq, 2);
    assert_eq!(events[2].seq, 3);
    let KernelStoreResponse::ArtifactLoaded(Some(loaded_blob)) = store
        .execute(KernelStoreRequest::LoadArtifact { sha256: blob_sha })
        .expect("load kernel artifact")
    else {
        panic!("expected ArtifactLoaded(Some)");
    };
    assert!(String::from_utf8_lossy(&loaded_blob.body).contains("sql_scripts_verified"));
}
