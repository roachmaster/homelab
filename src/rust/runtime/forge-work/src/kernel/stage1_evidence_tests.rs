//! Unit and in-memory component tests for authenticated Stage-1 evidence authority.

use crate::branch_guardian::feature_merge::{
    EvidenceResolver, EvidenceRule, FeatureMergePolicy, RemotePullRequest,
};
use crate::branch_guardian::Revision;
use crate::event_delivery::{StageOneArtifactRef, WorkspacePrReady, WorkspacePvcReady};
use crate::kernel::{
    frozen_feature_merge_policy_json, parse_frozen_feature_merge_policy, ArtifactBlob, KernelError,
    KernelStoreRequest, KernelStoreResponse, LifecycleKind, MemoryKernelStore,
    Stage1EvidenceAppendInput, Stage1EvidenceRule, StartOrchestrationCommand, SubEventPayload,
    TransitionAction, TransitionCommand, VisibilityBoundary, EXCLUDED_SHARED_VERIFIER_DB_ROLES,
    STAGE1_FEATURE_MERGE_POLICY_KIND, STAGE1_VERIFY_CAPABILITY,
};
use forge_core::io_client::IoClient;
use serde_json::json;
use std::collections::BTreeMap;
use uuid::Uuid;

fn test_policy() -> FeatureMergePolicy {
    FeatureMergePolicy {
        version: "stage1-1".into(),
        unit_test_run: EvidenceRule {
            suite: "unit".into(),
            execution_profile: "stage1".into(),
            verifier: "forge-ci-verifier".into(),
        },
        component_test_report: EvidenceRule {
            suite: "component".into(),
            execution_profile: "stage1".into(),
            verifier: "forge-ci-verifier".into(),
        },
    }
}

fn report_blob(
    rule: &EvidenceRule,
    tree: &str,
    result: &str,
) -> (ArtifactBlob, StageOneArtifactRef) {
    let body = serde_json::to_vec(&json!({
        "schema_version": 1,
        "policy_version": "stage1-1",
        "suite": rule.suite,
        "execution_profile": rule.execution_profile,
        "result": result,
        "candidate_tree_sha": tree,
    }))
    .unwrap();
    let blob = ArtifactBlob::from_bytes("application/json", body).unwrap();
    let reference = StageOneArtifactRef {
        locator: format!("stage1/{}/{}", rule.suite, &tree[..8]),
        sha256: blob.sha256.clone(),
    };
    (blob, reference)
}

#[test]
fn stage1_evidence_payload_and_frozen_policy_codec_roundtrip_and_reject_tampering() {
    let tree = "a".repeat(40);
    let payload = SubEventPayload::StageOneEvidence {
        stage: "stage1_verify".into(),
        locator: "stage1/unit/aaaaaaaa".into(),
        evidence_rule: "unit_test_run".into(),
        suite: "unit".into(),
        execution_profile: "stage1".into(),
        policy_version: "stage1-1".into(),
        candidate_tree_sha: tree.clone(),
    };
    payload.validate().unwrap();
    let encoded = payload.to_json_value();
    let decoded = SubEventPayload::from_json_value("stage1.evidence", &encoded).unwrap();
    assert_eq!(decoded, payload);

    // Unknown field must reject strictly.
    let mut bad = encoded.clone();
    bad["extra"] = json!("forged");
    assert!(matches!(
        SubEventPayload::from_json_value("stage1.evidence", &bad),
        Err(KernelError::PayloadCodec(_))
    ));

    // Frozen policy round-trip.
    let policy = test_policy();
    let (digest, spec) = frozen_feature_merge_policy_json(&policy).unwrap();
    assert_eq!(digest.len(), 64);
    let parsed =
        parse_frozen_feature_merge_policy(STAGE1_FEATURE_MERGE_POLICY_KIND, &spec).unwrap();
    assert_eq!(parsed.version, policy.version);
    assert_eq!(parsed.unit_test_run.verifier, "forge-ci-verifier");
    assert_eq!(parsed.component_test_report.verifier, "forge-ci-verifier");

    assert!(matches!(
        parse_frozen_feature_merge_policy("workflow_roles", &spec),
        Err(KernelError::Validation(_))
    ));
}

#[test]
fn memory_kernel_store_enforces_authenticated_stage1_evidence_and_guardian_resolution() {
    let base = MemoryKernelStore::new("mission-control", VisibilityBoundary::Internal);
    let policy = test_policy();
    let policy_digest = base.freeze_feature_merge_policy(&policy).unwrap();

    // Enroll entitled verifier + an unentitled second verifier.
    base.enroll_principal(
        "forge-ci-verifier",
        "mission-control",
        VisibilityBoundary::Internal,
        true,
    );
    base.grant_capability(
        "forge-ci-verifier",
        "mission-control",
        "homelab",
        STAGE1_VERIFY_CAPABILITY,
        VisibilityBoundary::Internal,
    );
    base.bind_session_role(
        "forge_ci_verifier",
        "forge-ci-verifier",
        "mission-control",
        VisibilityBoundary::Internal,
        true,
    )
    .unwrap();

    base.enroll_principal(
        "other-ci-verifier",
        "mission-control",
        VisibilityBoundary::Internal,
        true,
    );
    base.grant_capability(
        "other-ci-verifier",
        "mission-control",
        "homelab",
        STAGE1_VERIFY_CAPABILITY,
        VisibilityBoundary::Internal,
    );
    base.bind_session_role(
        "forge_other_verifier",
        "other-ci-verifier",
        "mission-control",
        VisibilityBoundary::Internal,
        true,
    )
    .unwrap();

    // Shared runtime roles are structurally forbidden from principal_session_bindings.
    for shared_role in EXCLUDED_SHARED_VERIFIER_DB_ROLES {
        assert!(
            matches!(
                base.bind_session_role(
                    shared_role,
                    "forge-ci-verifier",
                    "mission-control",
                    VisibilityBoundary::Internal,
                    true,
                ),
                Err(KernelError::Validation(_))
            ),
            "shared/non-verifier role `{shared_role}` must be excluded from session bindings"
        );
    }

    let corr_id = Uuid::new_v4();
    let work_item_id = Uuid::new_v4();
    let head_oid = "1".repeat(40);
    let tree_sha = "2".repeat(40);
    let t0 = 1_797_000_000_000i64;

    let worker_store = base.with_session_role("forge_coding_worker");
    let verifier_store = base.with_session_role("forge_ci_verifier");
    let unentitled_store = base.with_session_role("forge_other_verifier");
    let guardian_store = base.with_session_role("forge_coding_reconciler");

    worker_store
        .execute(KernelStoreRequest::Start {
            command: StartOrchestrationCommand {
                correlation_id: corr_id,
                parent_correlation_id: None,
                sub_event_id: Uuid::new_v4(),
                owner_id: "mission-control".into(),
                project_alias: "homelab".into(),
                lifecycle_kind: LifecycleKind::CiGate,
                visibility_boundary: VisibilityBoundary::Internal,
                initial_stage: "stage1_verify".into(),
                initial_queue: Some("ci.stage1".into()),
                policy_digest: Some(policy_digest.clone()),
                overview: json!({"candidate_tree_sha": tree_sha}),
                node_name: "stage1.started".into(),
                actor_id: "forge_coding_worker:codex".into(),
                idempotency_key: "start-stage1-1".into(),
                causation_ids: Vec::new(),
                artifact_sha256: None,
                title: "Stage-1 verification".into(),
                base_revision: Some(head_oid.clone()),
                metadata: BTreeMap::new(),
            },
            artifact: None,
            wakeup: None,
            now_unix_ms: t0,
        })
        .unwrap();

    base.bind_work_item(
        work_item_id,
        "mission-control",
        "homelab",
        "codex",
        &tree_sha,
        corr_id,
        &policy_digest,
    );

    let (unit_blob, unit_ref) = report_blob(&policy.unit_test_run, &tree_sha, "passed");
    let (comp_blob, comp_ref) = report_blob(&policy.component_test_report, &tree_sha, "passed");

    let make_input = |version: i64,
                      seq: i64,
                      sub_id: Uuid,
                      idem: &str,
                      rule: Stage1EvidenceRule,
                      claimed: Option<&str>,
                      blob: &ArtifactBlob,
                      locator: &str| {
        let (suite, profile) = match rule {
            Stage1EvidenceRule::UnitTestRun => ("unit", "stage1"),
            Stage1EvidenceRule::ComponentTestReport => ("component", "stage1"),
        };
        Stage1EvidenceAppendInput {
            correlation_id: corr_id,
            expected_version: version,
            expected_last_seq: seq,
            sub_event_id: sub_id,
            node_name: format!("stage1.{suite}"),
            claimed_actor_id: claimed.map(str::to_string),
            idempotency_key: idem.into(),
            causation_ids: Vec::new(),
            stage: "stage1_verify".into(),
            locator: locator.into(),
            evidence_rule: rule,
            suite: suite.into(),
            execution_profile: profile.into(),
            policy_version: "stage1-1".into(),
            candidate_tree_sha: tree_sha.clone(),
            artifact: blob.clone(),
            now_unix_ms: t0 + 1_000,
        }
    };

    // 1. Forged actor_id by entitled DB role -> Unauthorized, zero partial state.
    let forged_actor = verifier_store.append_stage1_evidence(&make_input(
        1,
        1,
        Uuid::new_v4(),
        "forged-actor-1",
        Stage1EvidenceRule::UnitTestRun,
        Some("other-ci-verifier"),
        &unit_blob,
        &unit_ref.locator,
    ));
    assert!(matches!(forged_actor, Err(KernelError::Unauthorized(_))));

    // 2. Shared DB role forging actor_id='forge-ci-verifier' -> Unauthorized, zero partial state.
    let shared_role_forge = worker_store.append_stage1_evidence(&make_input(
        1,
        1,
        Uuid::new_v4(),
        "shared-role-forge-1",
        Stage1EvidenceRule::UnitTestRun,
        Some("forge-ci-verifier"),
        &unit_blob,
        &unit_ref.locator,
    ));
    assert!(matches!(
        shared_role_forge,
        Err(KernelError::Unauthorized(_))
    ));

    // Shared DB role attempting non-Stage-1 transition with reserved verifier actor_id -> Unauthorized.
    let reserved_actor_bypass = worker_store.execute(KernelStoreRequest::Transition {
        correlation_id: corr_id,
        expected_version: 1,
        expected_last_seq: 1,
        command: TransitionCommand {
            sub_event_id: Uuid::new_v4(),
            node_name: "spoof.checkpoint".into(),
            actor_id: "forge-ci-verifier".into(),
            idempotency_key: "spoof-actor-1".into(),
            causation_ids: Vec::new(),
            artifact_sha256: Some(unit_blob.sha256.clone()),
            action: TransitionAction::BlockStage {
                lease_token: None,
                blocker_code: "spoof".into(),
                detail: "attempted actor hijack".into(),
            },
        },
        artifact: Some(unit_blob.clone()),
        wakeup: None,
        now_unix_ms: t0 + 500,
    });
    assert!(matches!(
        reserved_actor_bypass,
        Err(KernelError::Unauthorized(_))
    ));

    // 3. Dedicated DB role bound to an UNENTITLED principal under frozen policy -> Unauthorized.
    let unentitled = unentitled_store.append_stage1_evidence(&make_input(
        1,
        1,
        Uuid::new_v4(),
        "unentitled-1",
        Stage1EvidenceRule::UnitTestRun,
        Some("other-ci-verifier"),
        &unit_blob,
        &unit_ref.locator,
    ));
    assert!(matches!(unentitled, Err(KernelError::Unauthorized(_))));

    // Confirm ZERO partial state after all 4 denials!
    let KernelStoreResponse::Timeline { head, events } = guardian_store
        .execute(KernelStoreRequest::LoadTimeline {
            correlation_id: corr_id,
            after_seq: 0,
        })
        .unwrap()
    else {
        panic!("expected Timeline");
    };
    assert_eq!(head.version, 1);
    assert_eq!(head.last_seq, 1);
    assert_eq!(events.len(), 1);
    assert!(guardian_store
        .resolve_stage1_evidence_for_orchestration("homelab", corr_id, &tree_sha, &unit_ref)
        .unwrap()
        .is_none());

    // 4. Entitled verifier appends unit_test_run (via append_stage1_evidence with claimed_actor_id=None,
    //    proving actor_id is derived purely from session_role!) and component_test_report (via Transition).
    let unit_sub_id = Uuid::new_v4();
    let unit_receipt = verifier_store
        .append_stage1_evidence(&make_input(
            1,
            1,
            unit_sub_id,
            "stage1-unit-1",
            Stage1EvidenceRule::UnitTestRun,
            None,
            &unit_blob,
            &unit_ref.locator,
        ))
        .unwrap();
    assert_eq!(unit_receipt.version, 2);
    assert_eq!(unit_receipt.seq, 2);
    assert_eq!(unit_receipt.authenticated_principal, "forge-ci-verifier");
    assert_eq!(unit_receipt.authenticated_db_role, "forge_ci_verifier");
    assert_eq!(unit_receipt.policy_digest, policy_digest);

    let comp_sub_id = Uuid::new_v4();
    let KernelStoreResponse::Committed(comp_committed) = verifier_store
        .execute(KernelStoreRequest::Transition {
            correlation_id: corr_id,
            expected_version: 2,
            expected_last_seq: 2,
            command: TransitionCommand {
                sub_event_id: comp_sub_id,
                node_name: "stage1.component".into(),
                actor_id: "forge-ci-verifier".into(),
                idempotency_key: "stage1-comp-1".into(),
                causation_ids: vec![unit_sub_id],
                artifact_sha256: Some(comp_blob.sha256.clone()),
                action: TransitionAction::RecordStageOneEvidence {
                    stage: "stage1_verify".into(),
                    locator: comp_ref.locator.clone(),
                    evidence_rule: "component_test_report".into(),
                    suite: "component".into(),
                    execution_profile: "stage1".into(),
                    policy_version: "stage1-1".into(),
                    candidate_tree_sha: tree_sha.clone(),
                },
            },
            artifact: Some(comp_blob.clone()),
            wakeup: None,
            now_unix_ms: t0 + 2_000,
        })
        .unwrap()
    else {
        panic!("expected Committed");
    };
    assert!(!comp_committed.replayed);
    assert_eq!(comp_committed.head.version, 3);
    assert_eq!(comp_committed.event.actor_id, "forge-ci-verifier");

    // 5. Replayed sub-events (same sub_event_id, same idempotency_key, or same locator+sha256)
    //    must ALL be rejected as Conflict with zero partial state!
    let replay_sub_id = verifier_store.append_stage1_evidence(&make_input(
        3,
        3,
        unit_sub_id,
        "fresh-idem-1",
        Stage1EvidenceRule::UnitTestRun,
        Some("forge-ci-verifier"),
        &unit_blob,
        "stage1/unit/fresh-loc-1",
    ));
    assert!(matches!(replay_sub_id, Err(KernelError::Conflict(_))));

    let replay_idem = verifier_store.append_stage1_evidence(&make_input(
        3,
        3,
        Uuid::new_v4(),
        "stage1-unit-1",
        Stage1EvidenceRule::UnitTestRun,
        Some("forge-ci-verifier"),
        &unit_blob,
        "stage1/unit/fresh-loc-2",
    ));
    assert!(matches!(replay_idem, Err(KernelError::Conflict(_))));

    let replay_locator_sha = verifier_store.append_stage1_evidence(&make_input(
        3,
        3,
        Uuid::new_v4(),
        "fresh-idem-3",
        Stage1EvidenceRule::UnitTestRun,
        Some("forge-ci-verifier"),
        &unit_blob,
        &unit_ref.locator,
    ));
    assert!(matches!(replay_locator_sha, Err(KernelError::Conflict(_))));

    let KernelStoreResponse::Timeline { head, events } = guardian_store
        .execute(KernelStoreRequest::LoadTimeline {
            correlation_id: corr_id,
            after_seq: 0,
        })
        .unwrap()
    else {
        panic!("expected Timeline");
    };
    assert_eq!(head.version, 3);
    assert_eq!(head.last_seq, 3);
    assert_eq!(events.len(), 3);

    // 6. Guardian-side resolver resolves both artifacts and FeatureMergePolicy::check ACCEPTS!
    let ready = WorkspacePrReady {
        workspace: WorkspacePvcReady {
            owner: "mission-control".into(),
            project: "homelab".into(),
            agent: "codex".into(),
            namespace: "cicd".into(),
            claim: "forge-codex-proxy-smoke-workspace".into(),
            lease: Uuid::new_v4(),
            branch: "feature/codex".into(),
            head_sha: head_oid.clone(),
        },
        work_item_id,
        pr_number: 42,
        candidate_tree_sha: tree_sha.clone(),
        unit_test_run: unit_ref.clone(),
        component_test_report: comp_ref.clone(),
    };
    let remote = RemotePullRequest {
        number: 42,
        head_branch: "feature/codex".into(),
        base_branch: "main".into(),
        head: Revision {
            oid: head_oid,
            tree: tree_sha,
        },
    };
    let loaded_policy = guardian_store
        .load_frozen_feature_merge_policy(&policy_digest)
        .unwrap()
        .expect("frozen policy");
    let resolved_unit = guardian_store.resolve(&ready, &unit_ref).unwrap();
    let resolved_comp = guardian_store.resolve(&ready, &comp_ref).unwrap();
    assert_eq!(
        resolved_unit.as_ref().unwrap().authenticated_verifier,
        "forge-ci-verifier"
    );
    assert_eq!(
        resolved_comp.as_ref().unwrap().authenticated_verifier,
        "forge-ci-verifier"
    );
    let checked = loaded_policy
        .check(
            &ready,
            &remote,
            resolved_unit.as_ref(),
            resolved_comp.as_ref(),
        )
        .unwrap();
    assert_eq!(checked.pr_number(), 42);

    // 7. Revoking ci.verify.execute immediately prevents guardian resolution!
    base.revoke_capability(
        "forge-ci-verifier",
        "mission-control",
        "homelab",
        STAGE1_VERIFY_CAPABILITY,
    );
    assert!(guardian_store.resolve(&ready, &unit_ref).unwrap().is_none());
}
