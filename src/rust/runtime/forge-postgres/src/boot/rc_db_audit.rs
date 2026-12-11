//! SQL catalog, ACL, RLS, and `PgKernelStore` saga verification helpers for `DbTestDriver`.

use crate::boot::rc_db_driver::{
    CatalogAuditReport, RcSmokeTarget, EXPECTED_KERNEL_TABLES, MANAGED_RUNTIME_ROLES,
};
use crate::{PgKernelStore, PgSession};
use forge_core::io_client::IoClient;
use forge_work::event_delivery::{DeliveryEvent, DeliveryKind, DELIVERY_SCHEMA_VERSION};
use forge_work::kernel::{
    ArtifactBlob, ClaimSpec, KernelError, KernelStoreRequest, KernelStoreResponse, LifecycleKind,
    NodeRole, OrchestrationStatus, OutboxWakeup, StartOrchestrationCommand, TransitionAction,
    TransitionCommand, UsageMetrics, VisibilityBoundary,
};
use serde_json::json;
use std::collections::BTreeMap;
use uuid::Uuid;

pub(crate) fn verify_catalog_acls_and_rls(
    target: &RcSmokeTarget,
) -> Result<CatalogAuditReport, String> {
    let mut admin =
        PgSession::connect(target.role_config("postgres")).map_err(|e| e.to_string())?;

    let max_version: i32 = admin
        .call_scalar(
            "SELECT max(version) FROM forge_agent.schema_migrations",
            &[],
        )
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "empty forge_agent.schema_migrations".to_string())?;
    if max_version < 83 {
        return Err(format!("expected migration >= 83, found {max_version}"));
    }

    let cutover = admin
        .call_bool(
            "SELECT EXISTS(SELECT 1 FROM forge_agent.schema_migrations WHERE version = 55)",
            &[],
        )
        .map_err(|e| e.to_string())?;
    if cutover {
        return Err("apply.sql unexpectedly applied M55 pg_proxy_cutover".into());
    }

    let agent_tables: i64 = admin
        .call_scalar(
            "SELECT count(*) FROM information_schema.tables \
             WHERE table_schema = 'forge_agent' AND table_type = 'BASE TABLE'",
            &[],
        )
        .map_err(|e| e.to_string())?
        .unwrap_or(0);
    if agent_tables != 67 {
        return Err(format!(
            "expected 67 forge_agent base tables on the full migration chain, found {agent_tables}"
        ));
    }

    for table in EXPECTED_KERNEL_TABLES {
        let qualified = format!("forge_kernel.{table}");
        let exists = admin
            .call_bool("SELECT to_regclass($1) IS NOT NULL", &[&qualified])
            .map_err(|e| e.to_string())?;
        if !exists {
            return Err(format!("missing expected kernel table {qualified}"));
        }
    }

    let mut admitted_roles = Vec::with_capacity(MANAGED_RUNTIME_ROLES.len());
    for role in MANAGED_RUNTIME_ROLES {
        let mut session = PgSession::connect(target.role_config(role))
            .map_err(|e| format!("connect {role}: {e}"))?;
        let current = session
            .call_text("SELECT current_user::text", &[])
            .map_err(|e| format!("admit {role}: {e}"))?
            .unwrap_or_default();
        if current != role {
            return Err(format!("expected role {role}, observed `{current}`"));
        }
        admitted_roles.push(current);
    }

    let mut worker_db =
        PgSession::connect(target.role_config("forge_coding_worker")).map_err(|e| e.to_string())?;
    if worker_db
        .execute_count("DELETE FROM forge_kernel.sub_events", &[])
        .is_ok()
    {
        return Err("forge_coding_worker permitted DELETE on forge_kernel.sub_events".into());
    }
    if worker_db
        .execute_count(
            "UPDATE forge_kernel.artifacts SET media_type = 'text/plain'",
            &[],
        )
        .is_ok()
    {
        return Err("forge_coding_worker permitted UPDATE on forge_kernel.artifacts".into());
    }

    let mut relay_db =
        PgSession::connect(target.role_config("forge_event_relay")).map_err(|e| e.to_string())?;
    if relay_db
        .execute_count("DELETE FROM forge_kernel.orchestrations", &[])
        .is_ok()
    {
        return Err("forge_event_relay permitted DELETE on orchestrations".into());
    }

    let alpha_owner = format!("{}-alpha", target.owner);
    let beta_owner = format!("{}-beta", target.owner);
    let alpha_internal = PgKernelStore::new(
        target.role_config_for_owner("forge_coding_worker", &alpha_owner),
        VisibilityBoundary::Internal,
    );
    let alpha_external = PgKernelStore::new(
        target.role_config_for_owner("forge_coding_worker", &alpha_owner),
        VisibilityBoundary::External,
    );
    let beta_internal = PgKernelStore::new(
        target.role_config_for_owner("forge_coding_worker", &beta_owner),
        VisibilityBoundary::Internal,
    );

    let corr_id = Uuid::new_v4();
    alpha_internal
        .execute(KernelStoreRequest::Start {
            command: StartOrchestrationCommand {
                correlation_id: corr_id,
                parent_correlation_id: None,
                sub_event_id: Uuid::new_v4(),
                owner_id: alpha_owner,
                project_alias: "homelab".into(),
                lifecycle_kind: LifecycleKind::CiGate,
                visibility_boundary: VisibilityBoundary::Internal,
                initial_stage: "verify".into(),
                initial_queue: Some("ci:verify".into()),
                policy_digest: None,
                overview: json!({"pipeline": "release-candidate"}),
                node_name: "rc_rls_probe".into(),
                actor_id: "rc-driver".into(),
                idempotency_key: format!("rls-{corr_id}"),
                causation_ids: Vec::new(),
                artifact_sha256: None,
                title: "Verify RLS isolation".into(),
                base_revision: Some("d".repeat(40)),
                metadata: BTreeMap::new(),
            },
            artifact: None,
            wakeup: None,
            now_unix_ms: 1_796_900_000_000,
        })
        .map_err(|e| e.to_string())?;

    for (label, store) in [
        ("External boundary", &alpha_external),
        ("Cross-tenant owner", &beta_internal),
    ] {
        if !matches!(
            store.execute(KernelStoreRequest::LoadTimeline {
                correlation_id: corr_id,
                after_seq: 0,
            }),
            Err(KernelError::NotFound(_))
        ) {
            return Err(format!("{label} observed Internal alpha orchestration"));
        }
    }

    Ok(CatalogAuditReport {
        max_migration_version: max_version,
        forge_agent_base_tables: agent_tables,
        forge_kernel_tables: EXPECTED_KERNEL_TABLES.len(),
        admitted_roles,
    })
}

fn build_rc_release_promotion_wakeup(
    event_id: Uuid,
    corr_id: Uuid,
) -> Result<OutboxWakeup, String> {
    let delivery = DeliveryEvent {
        schema_version: DELIVERY_SCHEMA_VERSION,
        event_id,
        kind: DeliveryKind::ReleaseReady {
            version: format!("rc-smoke-{corr_id}"),
            roles: vec!["portal".into()],
        },
    };
    let payload: serde_json::Value =
        serde_json::from_slice(&delivery.to_payload().map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?;
    Ok(OutboxWakeup {
        stream_name: delivery.stream().into(),
        subject: delivery.subject(),
        payload,
    })
}

pub(crate) fn run_kernel_release_promotion_saga(target: &RcSmokeTarget) -> Result<(), String> {
    let store = PgKernelStore::new(
        target.role_config("forge_coding_worker"),
        VisibilityBoundary::Internal,
    );
    let relay_store = PgKernelStore::new(
        target.role_config("forge_event_relay"),
        VisibilityBoundary::Internal,
    );
    let corr_id = Uuid::new_v4();
    let start_event_id = Uuid::new_v4();
    let t0 = 1_796_910_000_000i64;
    let wakeup = build_rc_release_promotion_wakeup(start_event_id, corr_id)?;

    let KernelStoreResponse::Committed(started) = store
        .execute(KernelStoreRequest::Start {
            command: StartOrchestrationCommand {
                correlation_id: corr_id,
                parent_correlation_id: None,
                sub_event_id: start_event_id,
                owner_id: target.owner.clone(),
                project_alias: "homelab".into(),
                lifecycle_kind: LifecycleKind::ReleasePromotion,
                visibility_boundary: VisibilityBoundary::Internal,
                initial_stage: "rc_smoke".into(),
                initial_queue: Some("rc:smoke".into()),
                policy_digest: None,
                overview: json!({"stage": "release-candidate"}),
                node_name: "rc_promotion_started".into(),
                actor_id: "rc-db-driver".into(),
                idempotency_key: format!("rc-kstart-{corr_id}"),
                causation_ids: Vec::new(),
                artifact_sha256: None,
                title: "Verify kernel ReleasePromotion saga".into(),
                base_revision: Some("d".repeat(40)),
                metadata: BTreeMap::from([("pipeline".into(), "rc".into())]),
            },
            artifact: None,
            wakeup: Some(wakeup),
            now_unix_ms: t0,
        })
        .map_err(|e| e.to_string())?
    else {
        return Err("expected Committed on Start".into());
    };
    if started.head.status != OrchestrationStatus::Queued
        || started.event.node_role != NodeRole::Starting
    {
        return Err("unexpected initial kernel orchestration state".into());
    }

    let lease_token = Uuid::new_v4();
    let KernelStoreResponse::Claimed(Some(claimed)) = store
        .execute(KernelStoreRequest::ClaimNext(ClaimSpec {
            queue: "rc:smoke".into(),
            holder: "rc-consumer-double".into(),
            lease_token,
            sub_event_id: Uuid::new_v4(),
            node_name: "rc_smoke_claimed".into(),
            idempotency_key: format!("rc-kclaim-{corr_id}"),
            lease_ttl_secs: 120,
            now_unix_ms: t0 + 50,
        }))
        .map_err(|e| e.to_string())?
    else {
        return Err("expected Claimed(Some)".into());
    };

    if !matches!(
        store.execute(KernelStoreRequest::Transition {
            correlation_id: corr_id,
            expected_version: 1,
            expected_last_seq: 1,
            command: TransitionCommand {
                sub_event_id: Uuid::new_v4(),
                node_name: "stale_checkpoint".into(),
                actor_id: "rc-consumer-double".into(),
                idempotency_key: format!("rc-kstale-{corr_id}"),
                causation_ids: Vec::new(),
                artifact_sha256: None,
                action: TransitionAction::RecordCheckpoint {
                    lease_token,
                    step_index: 1,
                    summary: "stale".into(),
                    overview_patch: None,
                },
            },
            artifact: None,
            wakeup: None,
            now_unix_ms: t0 + 100,
        }),
        Err(KernelError::Conflict(_))
    ) {
        return Err("stale CAS transition did not fail closed with Conflict".into());
    }

    let blob = ArtifactBlob::from_bytes(
        "application/json",
        serde_json::to_vec(&json!({"rc_kernel_verified": true})).unwrap(),
    )
    .map_err(|e| e.to_string())?;
    let blob_sha = blob.sha256.clone();

    store
        .execute(KernelStoreRequest::Transition {
            correlation_id: corr_id,
            expected_version: claimed.head.version,
            expected_last_seq: claimed.head.last_seq,
            command: TransitionCommand {
                sub_event_id: Uuid::new_v4(),
                node_name: "rc_smoke_succeeded".into(),
                actor_id: "rc-consumer-double".into(),
                idempotency_key: format!("rc-kdone-{corr_id}"),
                causation_ids: vec![claimed.event.sub_event_id],
                artifact_sha256: Some(blob_sha.clone()),
                action: TransitionAction::CompleteSucceeded {
                    lease_token: Some(lease_token),
                    final_stage: "rc_smoke".into(),
                    result_revision: Some("d".repeat(40)),
                    summary: "RC kernel saga verified".into(),
                    usage: Some(UsageMetrics {
                        input_tokens: 64,
                        output_tokens: 32,
                        latency_ms: 12,
                        model: "rc-double".into(),
                    }),
                },
            },
            artifact: Some(blob),
            wakeup: None,
            now_unix_ms: t0 + 200,
        })
        .map_err(|e| e.to_string())?;

    let relay_session = Uuid::new_v4();
    let KernelStoreResponse::OutboxReserved(reserved) = relay_store
        .execute(KernelStoreRequest::ReserveOutbox {
            relay_session,
            limit: 16,
            lease_ttl_secs: 60,
            now_unix_ms: t0 + 250,
        })
        .map_err(|e| e.to_string())?
    else {
        return Err("expected OutboxReserved".into());
    };
    let seqs: Vec<i64> = reserved
        .iter()
        .filter(|r| r.correlation_id == corr_id)
        .map(|r| r.outbox_seq)
        .collect();
    if seqs.len() != 1 {
        return Err(format!(
            "expected 1 kernel outbox row, found {}",
            seqs.len()
        ));
    }
    relay_store
        .execute(KernelStoreRequest::ConfirmOutbox {
            relay_session,
            outbox_seqs: seqs,
            now_unix_ms: t0 + 300,
        })
        .map_err(|e| e.to_string())?;
    relay_store
        .execute(KernelStoreRequest::PruneOutbox { limit: 16 })
        .map_err(|e| e.to_string())?;

    let KernelStoreResponse::Timeline { head, events } = store
        .execute(KernelStoreRequest::LoadTimeline {
            correlation_id: corr_id,
            after_seq: 0,
        })
        .map_err(|e| e.to_string())?
    else {
        return Err("expected Timeline".into());
    };
    if head.status != OrchestrationStatus::Succeeded || events.len() != 3 {
        return Err("unexpected completed kernel timeline".into());
    }
    let KernelStoreResponse::ArtifactLoaded(Some(loaded)) = store
        .execute(KernelStoreRequest::LoadArtifact { sha256: blob_sha })
        .map_err(|e| e.to_string())?
    else {
        return Err("expected ArtifactLoaded(Some)".into());
    };
    if !String::from_utf8_lossy(&loaded.body).contains("rc_kernel_verified") {
        return Err("kernel artifact content mismatch".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rc_release_promotion_wakeup_satisfies_finding8_outbox_validation() {
        let corr_id = Uuid::new_v4();
        let event_id = Uuid::new_v4();
        let wakeup = build_rc_release_promotion_wakeup(event_id, corr_id).unwrap();
        let decoded = forge_work::kernel::validate_outbox_delivery(event_id, &wakeup).unwrap();
        assert_eq!(decoded.event_id, event_id);
        assert_eq!(decoded.stream(), "FORGE_RELEASES");
        assert_eq!(decoded.subject(), "forge.releases.ready");
    }
}
