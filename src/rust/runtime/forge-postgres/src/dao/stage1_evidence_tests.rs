//! Offline component tests for `PgStage1EvidenceStore` and `PgKernelStore`'s
//! authenticated Stage-1 evidence append + guardian-side resolution path.

use super::kernel_store::PgKernelStore;
use super::stage1_evidence::PgStage1EvidenceStore;
use super::stage1_evidence_test_double::{FakeOrch, FakeWorkItem, SharedFakeDb};
use chrono::DateTime;
use forge_core::io_client::IoClient;
use forge_work::branch_guardian::feature_merge::{
    EvidenceResolver, EvidenceRule, FeatureMergePolicy, RemotePullRequest,
};
use forge_work::branch_guardian::Revision;
use forge_work::event_delivery::{StageOneArtifactRef, WorkspacePrReady, WorkspacePvcReady};
use forge_work::kernel::{
    frozen_feature_merge_policy_json, ArtifactBlob, KernelError, KernelStoreRequest,
    KernelStoreResponse, Stage1EvidenceAppendInput, Stage1EvidenceRule, TransitionAction,
    TransitionCommand, VisibilityBoundary, STAGE1_FEATURE_MERGE_POLICY_KIND,
    STAGE1_VERIFY_CAPABILITY,
};
use serde_json::json;
use uuid::Uuid;

fn sample_policy() -> FeatureMergePolicy {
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

fn make_report(rule: &EvidenceRule, tree: &str) -> (ArtifactBlob, StageOneArtifactRef) {
    let body = serde_json::to_vec(&json!({
        "schema_version": 1,
        "policy_version": "stage1-1",
        "suite": rule.suite,
        "execution_profile": rule.execution_profile,
        "result": "passed",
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
fn pg_stage1_evidence_store_and_kernel_store_enforce_authenticated_authority_and_rollback_denials()
{
    let db = SharedFakeDb::new();
    let policy = sample_policy();
    let (policy_digest, policy_spec) = frozen_feature_merge_policy_json(&policy).unwrap();
    let corr_id = Uuid::new_v4();
    let work_item_id = Uuid::new_v4();
    let head_oid = "1".repeat(40);
    let tree_sha = "2".repeat(40);
    let t0 = 1_797_100_000_000i64;

    {
        let mut st = db.state.lock().unwrap();
        st.frozen_policies.insert(
            policy_digest.clone(),
            (STAGE1_FEATURE_MERGE_POLICY_KIND.into(), policy_spec),
        );
        st.principals
            .insert("forge-ci-verifier".into(), ("mission-control".into(), true));
        st.principals
            .insert("other-ci-verifier".into(), ("mission-control".into(), true));
        st.grants.push((
            "forge-ci-verifier".into(),
            "mission-control".into(),
            "homelab".into(),
            STAGE1_VERIFY_CAPABILITY.into(),
            false,
        ));
        st.grants.push((
            "other-ci-verifier".into(),
            "mission-control".into(),
            "homelab".into(),
            STAGE1_VERIFY_CAPABILITY.into(),
            false,
        ));
        st.session_bindings.insert(
            "forge_ci_verifier".into(),
            ("forge-ci-verifier".into(), "mission-control".into(), true),
        );
        st.session_bindings.insert(
            "forge_other_verifier".into(),
            ("other-ci-verifier".into(), "mission-control".into(), true),
        );
        st.orchestrations.insert(
            corr_id,
            FakeOrch {
                correlation_id: corr_id,
                owner_id: "mission-control".into(),
                project_alias: "homelab".into(),
                visibility_boundary: "internal".into(),
                current_stage: "stage1_verify".into(),
                status: "queued".into(),
                version: 1,
                last_seq: 1,
                policy_digest: Some(policy_digest.clone()),
                created_at: DateTime::from_timestamp_millis(t0).unwrap(),
            },
        );
        st.work_items.insert(
            work_item_id,
            FakeWorkItem {
                owner_id: "mission-control".into(),
                project_alias: "homelab".into(),
                owner_agent: "codex".into(),
                candidate_tree_sha: tree_sha.clone(),
                correlation_id: corr_id,
                policy_digest: policy_digest.clone(),
            },
        );
    }

    let verifier_stage1 = PgStage1EvidenceStore::with_transactions(
        "mission-control",
        "homelab",
        db.as_role("forge_ci_verifier"),
    );
    let verifier_kernel = PgKernelStore::with_transactions(
        "mission-control",
        VisibilityBoundary::Internal,
        db.as_role("forge_ci_verifier"),
    );
    let worker_stage1 = PgStage1EvidenceStore::with_transactions(
        "mission-control",
        "homelab",
        db.as_role("forge_coding_worker"),
    );
    let worker_kernel = PgKernelStore::with_transactions(
        "mission-control",
        VisibilityBoundary::Internal,
        db.as_role("forge_coding_worker"),
    );
    let unentitled_stage1 = PgStage1EvidenceStore::with_transactions(
        "mission-control",
        "homelab",
        db.as_role("forge_other_verifier"),
    );
    let guardian_stage1 = PgStage1EvidenceStore::with_transactions(
        "mission-control",
        "homelab",
        db.as_role("forge_coding_reconciler"),
    );

    let (unit_blob, unit_ref) = make_report(&policy.unit_test_run, &tree_sha);
    let (comp_blob, comp_ref) = make_report(&policy.component_test_report, &tree_sha);

    let mk = |version: i64,
              seq: i64,
              sub_id: Uuid,
              idem: &str,
              rule: Stage1EvidenceRule,
              claimed: Option<&str>,
              blob: &ArtifactBlob,
              locator: &str| {
        let suite = match rule {
            Stage1EvidenceRule::UnitTestRun => "unit",
            Stage1EvidenceRule::ComponentTestReport => "component",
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
            execution_profile: "stage1".into(),
            policy_version: "stage1-1".into(),
            candidate_tree_sha: tree_sha.clone(),
            artifact: blob.clone(),
            now_unix_ms: t0 + 1_000,
        }
    };

    // 1. Forged actor_id by entitled verifier -> Unauthorized, rolled back, zero partial state.
    assert!(matches!(
        verifier_stage1.append_evidence(&mk(
            1,
            1,
            Uuid::new_v4(),
            "forged-actor",
            Stage1EvidenceRule::UnitTestRun,
            Some("other-ci-verifier"),
            &unit_blob,
            &unit_ref.locator,
        )),
        Err(KernelError::Unauthorized(_))
    ));

    // 2. Shared DB role (forge_coding_worker) via PgStage1EvidenceStore AND via PgKernelStore::Transition -> Unauthorized.
    assert!(matches!(
        worker_stage1.append_evidence(&mk(
            1,
            1,
            Uuid::new_v4(),
            "shared-worker",
            Stage1EvidenceRule::UnitTestRun,
            Some("forge-ci-verifier"),
            &unit_blob,
            &unit_ref.locator,
        )),
        Err(KernelError::Unauthorized(_))
    ));
    assert!(matches!(
        worker_kernel.execute(KernelStoreRequest::Transition {
            correlation_id: corr_id,
            expected_version: 1,
            expected_last_seq: 1,
            command: TransitionCommand {
                sub_event_id: Uuid::new_v4(),
                node_name: "stage1.unit".into(),
                actor_id: "forge-ci-verifier".into(),
                idempotency_key: "shared-worker-tx".into(),
                causation_ids: Vec::new(),
                artifact_sha256: Some(unit_blob.sha256.clone()),
                action: TransitionAction::RecordStageOneEvidence {
                    stage: "stage1_verify".into(),
                    locator: unit_ref.locator.clone(),
                    evidence_rule: "unit_test_run".into(),
                    suite: "unit".into(),
                    execution_profile: "stage1".into(),
                    policy_version: "stage1-1".into(),
                    candidate_tree_sha: tree_sha.clone(),
                },
            },
            artifact: Some(unit_blob.clone()),
            wakeup: None,
            now_unix_ms: t0 + 1_000,
        }),
        Err(KernelError::Unauthorized(_))
    ));

    // 3. Dedicated role bound to an unentitled principal under frozen policy -> Unauthorized.
    assert!(matches!(
        unentitled_stage1.append_evidence(&mk(
            1,
            1,
            Uuid::new_v4(),
            "unentitled-role",
            Stage1EvidenceRule::UnitTestRun,
            Some("other-ci-verifier"),
            &unit_blob,
            &unit_ref.locator,
        )),
        Err(KernelError::Unauthorized(_))
    ));

    assert_eq!(*db.committed.lock().unwrap(), 0);
    assert_eq!(*db.rolled_back.lock().unwrap(), 4);
    {
        let st = db.state.lock().unwrap();
        assert_eq!(st.orchestrations[&corr_id].version, 1);
        assert!(st.sub_events.is_empty());
        assert!(st.attestations.is_empty());
        assert!(st.artifacts.is_empty());
    }

    // 4. Entitled verifier appends unit_test_run (via PgStage1EvidenceStore, claimed_actor_id = None)
    //    and component_test_report (via PgKernelStore::Transition -> routes through append_stage1_evidence).
    let unit_sub_id = Uuid::new_v4();
    let unit_rcpt = verifier_stage1
        .append_evidence(&mk(
            1,
            1,
            unit_sub_id,
            "unit-ok",
            Stage1EvidenceRule::UnitTestRun,
            None,
            &unit_blob,
            &unit_ref.locator,
        ))
        .unwrap();
    assert_eq!(unit_rcpt.version, 2);
    assert_eq!(unit_rcpt.seq, 2);
    assert_eq!(unit_rcpt.authenticated_principal, "forge-ci-verifier");
    assert_eq!(unit_rcpt.authenticated_db_role, "forge_ci_verifier");

    let comp_sub_id = Uuid::new_v4();
    let KernelStoreResponse::Committed(comp_ev) = verifier_kernel
        .execute(KernelStoreRequest::Transition {
            correlation_id: corr_id,
            expected_version: 2,
            expected_last_seq: 2,
            command: TransitionCommand {
                sub_event_id: comp_sub_id,
                node_name: "stage1.component".into(),
                actor_id: "forge-ci-verifier".into(),
                idempotency_key: "comp-ok".into(),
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
    assert!(!comp_ev.replayed);
    assert_eq!(comp_ev.head.version, 3);
    assert_eq!(comp_ev.event.actor_id, "forge-ci-verifier");

    // Verify PgKernelStore NEVER issued a raw INSERT INTO forge_kernel.sub_events for Stage-1 evidence!
    assert!(db
        .executed_sql
        .lock()
        .unwrap()
        .iter()
        .all(|(_, sql)| !sql.contains("INSERT INTO forge_kernel.sub_events")));

    // 5. Replayed sub-event (duplicate sub_event_id, duplicate idempotency_key, duplicate locator+sha256)
    //    must each fail with Conflict and leave zero partial state!
    let commits_before_replay = *db.committed.lock().unwrap();
    assert!(matches!(
        verifier_stage1.append_evidence(&mk(
            3,
            3,
            unit_sub_id,
            "replay-fresh-idem",
            Stage1EvidenceRule::UnitTestRun,
            Some("forge-ci-verifier"),
            &unit_blob,
            "stage1/unit/other-loc",
        )),
        Err(KernelError::Conflict(_))
    ));
    assert!(matches!(
        verifier_stage1.append_evidence(&mk(
            3,
            3,
            Uuid::new_v4(),
            "unit-ok",
            Stage1EvidenceRule::UnitTestRun,
            Some("forge-ci-verifier"),
            &unit_blob,
            "stage1/unit/other-loc-2",
        )),
        Err(KernelError::Conflict(_))
    ));
    assert!(matches!(
        verifier_stage1.append_evidence(&mk(
            3,
            3,
            Uuid::new_v4(),
            "replay-fresh-idem-3",
            Stage1EvidenceRule::UnitTestRun,
            Some("forge-ci-verifier"),
            &unit_blob,
            &unit_ref.locator,
        )),
        Err(KernelError::Conflict(_))
    ));
    assert_eq!(*db.committed.lock().unwrap(), commits_before_replay);
    {
        let st = db.state.lock().unwrap();
        assert_eq!(st.orchestrations[&corr_id].version, 3);
        assert_eq!(st.sub_events.len(), 2);
        assert_eq!(st.attestations.len(), 2);
    }

    // 6. Guardian resolves both artifacts via PgStage1EvidenceStore (EvidenceResolver) and
    //    FeatureMergePolicy::check ACCEPTS the merge!
    let loaded_policy = guardian_stage1
        .load_frozen_feature_merge_policy(&policy_digest)
        .unwrap()
        .expect("frozen policy");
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
        pr_number: 77,
        candidate_tree_sha: tree_sha.clone(),
        unit_test_run: unit_ref.clone(),
        component_test_report: comp_ref.clone(),
    };
    let remote = RemotePullRequest {
        number: 77,
        head_branch: "feature/codex".into(),
        base_branch: "main".into(),
        head: Revision {
            oid: head_oid,
            tree: tree_sha.clone(),
        },
    };
    let resolved_unit = guardian_stage1.resolve(&ready, &unit_ref).unwrap();
    let resolved_comp = guardian_stage1.resolve(&ready, &comp_ref).unwrap();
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
    assert_eq!(checked.pr_number(), 77);

    // Direct orchestration resolution works identically.
    assert!(guardian_stage1
        .resolve_for_orchestration(corr_id, &tree_sha, &unit_ref)
        .unwrap()
        .is_some());
}

#[test]
fn pg_kernel_store_principal_enforcement_also_denies_unenrolled_transition_before_mutation() {
    let db = SharedFakeDb::new();
    let corr_id = Uuid::new_v4();
    let t0 = 1_797_100_000_000i64;
    db.state.lock().unwrap().orchestrations.insert(
        corr_id,
        FakeOrch {
            correlation_id: corr_id,
            owner_id: "mission-control".into(),
            project_alias: "homelab".into(),
            visibility_boundary: "internal".into(),
            current_stage: "stage1_verify".into(),
            status: "queued".into(),
            version: 1,
            last_seq: 1,
            policy_digest: None,
            created_at: DateTime::from_timestamp_millis(t0).unwrap(),
        },
    );

    let enforced = PgKernelStore::with_transactions(
        "mission-control",
        VisibilityBoundary::Internal,
        db.as_role("forge_coding_worker"),
    )
    .with_principal_enforcement(true);

    let denied = enforced.execute(KernelStoreRequest::Transition {
        correlation_id: corr_id,
        expected_version: 1,
        expected_last_seq: 1,
        command: TransitionCommand {
            sub_event_id: Uuid::new_v4(),
            node_name: "stage1.spoof".into(),
            actor_id: "unenrolled-actor".into(),
            idempotency_key: "tx-unenrolled-1".into(),
            causation_ids: Vec::new(),
            artifact_sha256: None,
            action: TransitionAction::BlockStage {
                lease_token: None,
                blocker_code: "test".into(),
                detail: "should reject before mutation".into(),
            },
        },
        artifact: None,
        wakeup: None,
        now_unix_ms: t0 + 500,
    });
    assert!(matches!(denied, Err(KernelError::Unauthorized(_))));
    assert_eq!(*db.committed.lock().unwrap(), 0);
    assert_eq!(*db.rolled_back.lock().unwrap(), 1);
    assert!(db
        .executed_sql
        .lock()
        .unwrap()
        .iter()
        .any(|(_, s)| s.contains("FROM forge_kernel.principals")));
    assert!(db
        .executed_sql
        .lock()
        .unwrap()
        .iter()
        .all(|(_, s)| !s.contains("UPDATE ") && !s.contains("INSERT ")));

    // Non-privileged dynamic worker transitions (e.g., Drive packet pod claims)
    // remain unaffected by Stage-1 / privileged-transition capability checks.
    let drive_claim = enforced.execute(KernelStoreRequest::Transition {
        correlation_id: corr_id,
        expected_version: 1,
        expected_last_seq: 1,
        command: TransitionCommand {
            sub_event_id: Uuid::new_v4(),
            node_name: "drive.packet_leased".into(),
            actor_id: "mac.worker.mac-mini-pod-0".into(),
            idempotency_key: "tx-drive-claim-1".into(),
            causation_ids: Vec::new(),
            artifact_sha256: None,
            action: TransitionAction::AcquireLease {
                stage: "stage1_verify".into(),
                queue: "ci.stage1".into(),
                holder: "mac-mini-pod-0".into(),
                lease_token: Uuid::new_v4(),
                lease_ttl_secs: 300,
            },
        },
        artifact: None,
        wakeup: None,
        now_unix_ms: t0 + 600,
    });
    assert!(
        matches!(drive_claim, Ok(KernelStoreResponse::Committed(_))),
        "dynamic drive packet worker transition must commit without failing principal enforcement: {drive_claim:?}"
    );
}
