//! Offline regression tests for Codex Slice 2 confirmation review defects on `MemoryKernelStore`.

use super::{
    ArtifactBlob, KernelError, KernelStoreRequest, KernelStoreResponse, LifecycleKind,
    MemoryKernelStore, StartOrchestrationCommand, TransitionAction, TransitionCommand,
    VisibilityBoundary,
};
use forge_core::io_client::IoClient;
use serde_json::json;
use std::collections::BTreeMap;
use uuid::Uuid;

fn make_start_cmd(
    corr_id: Uuid,
    owner_id: &str,
    boundary: VisibilityBoundary,
    idem: &str,
    artifact_sha256: Option<String>,
) -> StartOrchestrationCommand {
    StartOrchestrationCommand {
        correlation_id: corr_id,
        parent_correlation_id: None,
        sub_event_id: Uuid::new_v4(),
        owner_id: owner_id.into(),
        project_alias: "homelab".into(),
        lifecycle_kind: LifecycleKind::CodingTask,
        visibility_boundary: boundary,
        initial_stage: "implement".into(),
        initial_queue: Some("coding.codex".into()),
        policy_digest: None,
        overview: json!({"finding": 1}),
        node_name: "coding.started".into(),
        actor_id: "operator".into(),
        idempotency_key: idem.into(),
        causation_ids: Vec::new(),
        artifact_sha256,
        title: "Artifact entitlement regression".into(),
        base_revision: None,
        metadata: BTreeMap::new(),
    }
}

#[test]
fn confirm_finding1_memory_kernel_store_rejects_unentitled_or_mismatched_artifact_reference() {
    let internal = MemoryKernelStore::new("leo", VisibilityBoundary::Internal);
    let external = internal.with_boundary(VisibilityBoundary::External);
    let other_owner = internal.with_scope("other-owner", VisibilityBoundary::Internal);
    let t0 = 1_796_860_000_000i64;

    // 1. Internal store attaches a secret artifact to an internal orchestration.
    let internal_secret =
        ArtifactBlob::from_bytes("text/plain", b"internal-only secret diff".to_vec()).unwrap();
    let int_id = Uuid::new_v4();
    internal
        .execute(KernelStoreRequest::Start {
            command: make_start_cmd(
                int_id,
                "leo",
                VisibilityBoundary::Internal,
                "start-int-secret",
                Some(internal_secret.sha256.clone()),
            ),
            artifact: Some(internal_secret.clone()),
            wakeup: None,
            now_unix_ms: t0,
        })
        .unwrap();

    // Baseline: external cannot read internal_secret directly.
    assert_eq!(
        external
            .execute(KernelStoreRequest::LoadArtifact {
                sha256: internal_secret.sha256.clone(),
            })
            .unwrap(),
        KernelStoreResponse::ArtifactLoaded(None)
    );

    // 2. External attempts Start referencing internal_secret.sha256 without supplying bytes.
    let ext_attack_start_id = Uuid::new_v4();
    let start_attack = external.execute(KernelStoreRequest::Start {
        command: make_start_cmd(
            ext_attack_start_id,
            "leo",
            VisibilityBoundary::External,
            "attack-start-ref",
            Some(internal_secret.sha256.clone()),
        ),
        artifact: None,
        wakeup: None,
        now_unix_ms: t0 + 1_000,
    });
    assert!(
        matches!(start_attack, Err(KernelError::Unauthorized(_))),
        "external Start referencing internal artifact without bytes must be rejected as Unauthorized, got {start_attack:?}"
    );

    // 3. External legitimately starts an external orchestration, then attempts Transition
    //    referencing internal_secret.sha256 without supplying bytes.
    let ext_id = Uuid::new_v4();
    external
        .execute(KernelStoreRequest::Start {
            command: make_start_cmd(
                ext_id,
                "leo",
                VisibilityBoundary::External,
                "start-ext-legit",
                None,
            ),
            artifact: None,
            wakeup: None,
            now_unix_ms: t0 + 2_000,
        })
        .unwrap();

    let transition_attack = external.execute(KernelStoreRequest::Transition {
        correlation_id: ext_id,
        expected_version: 1,
        expected_last_seq: 1,
        command: TransitionCommand {
            sub_event_id: Uuid::new_v4(),
            node_name: "attack.attach".into(),
            actor_id: "external-worker".into(),
            idempotency_key: "attack-tx-ref".into(),
            causation_ids: Vec::new(),
            artifact_sha256: Some(internal_secret.sha256.clone()),
            action: TransitionAction::BlockStage {
                lease_token: None,
                blocker_code: "awaiting_review".into(),
                detail: "attempt to attach internal artifact".into(),
            },
        },
        artifact: None,
        wakeup: None,
        now_unix_ms: t0 + 3_000,
    });
    assert!(
        matches!(transition_attack, Err(KernelError::Unauthorized(_))),
        "external Transition referencing internal artifact without bytes must be rejected as Unauthorized, got {transition_attack:?}"
    );

    // 4. External attempts Transition with decoy blob whose sha256 != command.artifact_sha256.
    let decoy = ArtifactBlob::from_bytes("text/plain", b"decoy bytes".to_vec()).unwrap();
    let decoy_attack = external.execute(KernelStoreRequest::Transition {
        correlation_id: ext_id,
        expected_version: 1,
        expected_last_seq: 1,
        command: TransitionCommand {
            sub_event_id: Uuid::new_v4(),
            node_name: "attack.decoy".into(),
            actor_id: "external-worker".into(),
            idempotency_key: "attack-decoy-ref".into(),
            causation_ids: Vec::new(),
            artifact_sha256: Some(internal_secret.sha256.clone()),
            action: TransitionAction::BlockStage {
                lease_token: None,
                blocker_code: "awaiting_review".into(),
                detail: "decoy blob mismatch".into(),
            },
        },
        artifact: Some(decoy),
        wakeup: None,
        now_unix_ms: t0 + 4_000,
    });
    assert!(
        matches!(decoy_attack, Err(KernelError::Validation(_))),
        "mismatched supplied artifact blob vs command.artifact_sha256 must reject as Validation, got {decoy_attack:?}"
    );

    // 5. External still cannot read internal_secret after all rejected attempts.
    assert_eq!(
        external
            .execute(KernelStoreRequest::LoadArtifact {
                sha256: internal_secret.sha256.clone(),
            })
            .unwrap(),
        KernelStoreResponse::ArtifactLoaded(None)
    );

    // 6. Cross-owner client also cannot attach internal_secret by digest alone.
    let cross_owner_attack = other_owner.execute(KernelStoreRequest::Start {
        command: make_start_cmd(
            Uuid::new_v4(),
            "other-owner",
            VisibilityBoundary::Internal,
            "cross-owner-ref",
            Some(internal_secret.sha256.clone()),
        ),
        artifact: None,
        wakeup: None,
        now_unix_ms: t0 + 5_000,
    });
    assert!(
        matches!(cross_owner_attack, Err(KernelError::Unauthorized(_))),
        "other owner referencing unowned artifact digest must reject as Unauthorized, got {cross_owner_attack:?}"
    );

    // 7. Legitimate path: external supplies matching hash-verified bytes, then re-references
    //    that same digest without bytes on another external orchestration because it now holds
    //    read entitlement through its visible orchestration.
    let ext_blob = ArtifactBlob::from_bytes("text/plain", b"external output".to_vec()).unwrap();
    external
        .execute(KernelStoreRequest::Transition {
            correlation_id: ext_id,
            expected_version: 1,
            expected_last_seq: 1,
            command: TransitionCommand {
                sub_event_id: Uuid::new_v4(),
                node_name: "ext.attach".into(),
                actor_id: "external-worker".into(),
                idempotency_key: "ext-attach-1".into(),
                causation_ids: Vec::new(),
                artifact_sha256: Some(ext_blob.sha256.clone()),
                action: TransitionAction::BlockStage {
                    lease_token: None,
                    blocker_code: "awaiting_review".into(),
                    detail: "legitimate external artifact".into(),
                },
            },
            artifact: Some(ext_blob.clone()),
            wakeup: None,
            now_unix_ms: t0 + 6_000,
        })
        .unwrap();

    let ext_id_2 = Uuid::new_v4();
    let reused = external
        .execute(KernelStoreRequest::Start {
            command: make_start_cmd(
                ext_id_2,
                "leo",
                VisibilityBoundary::External,
                "start-ext-reuse",
                Some(ext_blob.sha256.clone()),
            ),
            artifact: None,
            wakeup: None,
            now_unix_ms: t0 + 7_000,
        })
        .expect("re-referencing an artifact already visible in caller boundary must succeed");
    assert!(matches!(reused, KernelStoreResponse::Committed(_)));
}
