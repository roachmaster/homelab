//! Disposable PostgreSQL 16 integration tests for:
//! 1. Production `PgGuardianStore` (`GuardianStorePort`) over migration `0087`'s
//!    `forge_kernel.branch_anchors`, `forge_kernel.branch_defects`, and `0083`/`0084`
//!    `orchestrations`/`sub_events`/`outbox` (claim, settle, excise, defect write/read,
//!    and Slice 6 `QuarantinePrecheck` fail -> pass -> resolve).
//! 2. Idempotent `sql/management/enroll-kernel-principals.sql` (run twice as
//!    `forge_agent_owner` with zero row or timestamp drift) and proof that
//!    `drive.packet.notify@1` admission fails with 403/Unauthorized before enrollment
//!    and succeeds immediately after enrollment.

#![cfg(feature = "test-support")]

use forge_core::io_client::IoClient;
use forge_postgres::pg_fixture::{pg16_available, DisposablePostgresCluster};
use forge_postgres::runner_composition::create_drive_packet_service;
use forge_postgres::{PgConfig, PgGuardianStore};
use forge_work::branch_guardian::dlq::DefectStatus;
use forge_work::branch_guardian::{
    BranchGuardian, BranchGuardianConfig, BranchPublished, Decision, ExciseNotice, GateFailure,
    GitRequest, GitResponse, GuardianError, Receipt, RefusalReason, Revision, Staged,
    VerificationOrder, Verify,
};
use forge_work::drive_packet::{
    decode, DrivePacketDispatchPort, DrivePacketError, DrivePacketRoute,
};
use serde_json::{json, Value};
use std::marker::PhantomData;
use std::sync::Mutex;
use uuid::Uuid;

struct FnPort<Req, Res, Err, F>(F, PhantomData<fn(Req) -> Result<Res, Err>>);

impl<Req, Res, Err, F: Fn(Req) -> Result<Res, Err>> FnPort<Req, Res, Err, F> {
    fn new(f: F) -> Self {
        Self(f, PhantomData)
    }
}

impl<Req, Res, Err, F: Fn(Req) -> Result<Res, Err>> IoClient for FnPort<Req, Res, Err, F> {
    type Request = Req;
    type Response = Res;
    type Error = Err;

    fn execute(&self, request: Req) -> Result<Res, Err> {
        (self.0)(request)
    }
}

fn sha40(ch: char) -> String {
    std::iter::repeat_n(ch, 40).collect()
}

fn rev(oid_ch: char, tree_ch: char) -> Revision {
    Revision {
        oid: sha40(oid_ch),
        tree: sha40(tree_ch),
    }
}

fn work_config() -> forge_work::work_config::WorkApiConfig {
    forge_work::work_config::parse_work_config(&json!({
        "owner": "mission-control",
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
                "resource_profile": "forge-coding-v10"
            }
        },
        "project_workflows": {
            "homelab": {
                "author_profile": "grok-primary",
                "reviewer_profile": "codex-primary"
            }
        },
        "workflow_policy_compatibility": "forge-frozen-workflow-roles-v1"
    }))
    .unwrap()
}

fn drive_packet_body(request_id: &str, idem: &str) -> Value {
    json!({
        "kind": "drive_packet_notify",
        "request_id": request_id,
        "project_alias": "homelab",
        "packet_kind": "candidate_test",
        "drive_folder_path": "ide/homelab-guardian-enrollment-proof",
        "drive_folder_id": "12RjFoRl7-n7Y_uKE__Z2RvSpaE7TJB62",
        "patch_file_name": "guardian-enrollment-proof.patch",
        "bundle_file_name": "guardian-enrollment-proof.zip",
        "manifest_file_name": "IMPLEMENTATION_MANIFEST",
        "packet_sha256": "4".repeat(64),
        "base_revision": "ee58a1399edcca5fe5e2625ec973c2f9cab648a4",
        "target_branch": "rc/guardian-enrollment-proof",
        "summary": "Verify kernel principal enrollment gates drive.packet.notify admission",
        "idempotency_key": idem,
    })
}

#[test]
fn pg_guardian_store_exercises_real_0087_claim_settle_excise_defects_and_precheck() {
    if !pg16_available() {
        return;
    }
    let cluster = DisposablePostgresCluster::start().unwrap();
    cluster
        .enroll_kernel_principals("mission-control", "homelab")
        .unwrap();

    let reconciler_pg = PgConfig {
        host: cluster.root.display().to_string(),
        user: "forge_coding_reconciler".into(),
        ..PgConfig::new("mission-control")
    };
    let store = PgGuardianStore::new(reconciler_pg, "homelab");

    let base = rev('1', 'a');
    store
        .initialize_anchor(BranchGuardianConfig::Main, &base)
        .unwrap();
    store
        .initialize_anchor(BranchGuardianConfig::Rc, &base)
        .unwrap();
    store
        .initialize_anchor(BranchGuardianConfig::Release, &base)
        .unwrap();

    // 1. Main promotes good candidate `cand1` from feature/agy and commits workspace wake.
    let cand1 = rev('2', 'b');
    let main_git_ok = FnPort::new(|req: GitRequest| match req {
        GitRequest::FetchAndStage { event, healthy, .. } => Ok(GitResponse::Staged(Staged {
            source_oid: event.after_oid,
            head: healthy,
            candidate: cand1.clone(),
        })),
        GitRequest::Promote { candidate, .. } => Ok(GitResponse::Observed(candidate)),
        other => panic!("unexpected main git request: {other:?}"),
    });
    let pass_suites = FnPort::new(|verify: Verify| {
        Ok(Receipt {
            verified: verify,
            outcome: Ok(()),
        })
    });
    let main_guardian = BranchGuardian::new(
        "roachmaster/homelab",
        "homelab",
        BranchGuardianConfig::Main,
        &main_git_ok,
        &pass_suites,
        &store,
    );
    let main_decision = main_guardian
        .evaluate(BranchPublished {
            repository: "roachmaster/homelab".into(),
            ref_name: "refs/heads/feature/agy".into(),
            before_oid: base.oid.clone(),
            after_oid: cand1.oid.clone(),
        })
        .unwrap();
    assert_eq!(main_decision, Decision::Promoted(cand1.clone()));
    let main_anchor = store
        .read_anchor(BranchGuardianConfig::Main)
        .unwrap()
        .unwrap();
    assert_eq!(main_anchor.healthy, cand1);
    assert_eq!(main_anchor.anchor_epoch, 2);
    assert_eq!(main_anchor.last_action, "promoted");
    assert!(main_anchor.active_turn_id.is_none());

    // 2. Release refuses an unpromoted candidate with no qualifying H_rc receipt.
    let rel_git = FnPort::new(|req: GitRequest| match req {
        GitRequest::InspectRef { event, healthy, .. } => Ok(GitResponse::Staged(Staged {
            source_oid: event.after_oid,
            head: healthy,
            candidate: cand1.clone(),
        })),
        GitRequest::Promote { candidate, .. } => Ok(GitResponse::Observed(candidate)),
        other => panic!("unexpected release git request: {other:?}"),
    });
    let rel_guardian = BranchGuardian::new(
        "roachmaster/homelab",
        "homelab",
        BranchGuardianConfig::Release,
        &rel_git,
        &pass_suites,
        &store,
    );
    let refused = rel_guardian
        .evaluate(BranchPublished {
            repository: "roachmaster/homelab".into(),
            ref_name: "refs/heads/rc".into(),
            before_oid: base.oid.clone(),
            after_oid: cand1.oid.clone(),
        })
        .unwrap();
    assert_eq!(
        refused,
        Decision::Refused {
            reason: RefusalReason::NoQualifyingReceipt,
        }
    );

    // 3. Rc promotes `cand1` (resolving author=agy from Main's promoted orchestration),
    //    then Release promotes `cand1` using Rc's qualifying receipt.
    let rc_git_ok = FnPort::new(|req: GitRequest| match req {
        GitRequest::FetchAndStage { event, healthy, .. } => Ok(GitResponse::Staged(Staged {
            source_oid: event.after_oid,
            head: healthy,
            candidate: cand1.clone(),
        })),
        GitRequest::Promote { candidate, .. } => Ok(GitResponse::Observed(candidate)),
        other => panic!("unexpected rc git request: {other:?}"),
    });
    let rc_guardian = BranchGuardian::new(
        "roachmaster/homelab",
        "homelab",
        BranchGuardianConfig::Rc,
        &rc_git_ok,
        &pass_suites,
        &store,
    );
    assert_eq!(
        rc_guardian
            .evaluate(BranchPublished {
                repository: "roachmaster/homelab".into(),
                ref_name: "refs/heads/main".into(),
                before_oid: base.oid.clone(),
                after_oid: cand1.oid.clone(),
            })
            .unwrap(),
        Decision::Promoted(cand1.clone())
    );
    assert_eq!(
        rel_guardian
            .evaluate(BranchPublished {
                repository: "roachmaster/homelab".into(),
                ref_name: "refs/heads/rc".into(),
                before_oid: base.oid.clone(),
                after_oid: cand1.oid.clone(),
            })
            .unwrap(),
        Decision::Promoted(cand1.clone())
    );
    let rel_anchor = store
        .read_anchor(BranchGuardianConfig::Release)
        .unwrap()
        .unwrap();
    assert_eq!(rel_anchor.healthy, cand1);
    assert_eq!(rel_anchor.last_action, "promoted");

    // 4. Main promotes `cand2` from feature/agy, then Rc FAILS Order-3 on `cand2`:
    //    writes `branch_defects` row (`failed_tier='rc', required_order=3`) + dual outbox.
    let cand2 = rev('3', 'c');
    let main_git_c2 = FnPort::new(|req: GitRequest| match req {
        GitRequest::FetchAndStage { event, healthy, .. } => Ok(GitResponse::Staged(Staged {
            source_oid: event.after_oid,
            head: healthy,
            candidate: cand2.clone(),
        })),
        GitRequest::Promote { candidate, .. } => Ok(GitResponse::Observed(candidate)),
        other => panic!("unexpected main c2 git request: {other:?}"),
    });
    let main_c2 = BranchGuardian::new(
        "roachmaster/homelab",
        "homelab",
        BranchGuardianConfig::Main,
        &main_git_c2,
        &pass_suites,
        &store,
    );
    assert_eq!(
        main_c2
            .evaluate(BranchPublished {
                repository: "roachmaster/homelab".into(),
                ref_name: "refs/heads/feature/agy".into(),
                before_oid: cand1.oid.clone(),
                after_oid: cand2.oid.clone(),
            })
            .unwrap(),
        Decision::Promoted(cand2.clone())
    );

    let rc_fail_artifact = store
        .store_artifact("application/json", br#"{"repro":"rc-smoke","ok":false}"#)
        .unwrap();
    let rc_git_fail = FnPort::new(|req: GitRequest| match req {
        GitRequest::FetchAndStage { event, healthy, .. } => Ok(GitResponse::Staged(Staged {
            source_oid: event.after_oid,
            head: cand2.clone(),
            candidate: cand2.clone(),
        })),
        GitRequest::CompareAndSwapReset { healthy, .. } => Ok(GitResponse::Observed(healthy)),
        other => panic!("unexpected rc fail git request: {other:?}"),
    });
    let rc_fail_suites = FnPort::new(|verify: Verify| {
        assert_eq!(verify.order, VerificationOrder::RcExternalBrowserE2e);
        Ok(Receipt {
            verified: verify,
            outcome: Err(GateFailure {
                repro_target: "rc-smoke".into(),
                summary: "order-3 browser e2e failed on cand2".into(),
                artifact_sha256: rc_fail_artifact.clone(),
            }),
        })
    });
    let rc_fail_guardian = BranchGuardian::new(
        "roachmaster/homelab",
        "homelab",
        BranchGuardianConfig::Rc,
        &rc_git_fail,
        &rc_fail_suites,
        &store,
    );
    let rc_quarantined = rc_fail_guardian
        .evaluate(BranchPublished {
            repository: "roachmaster/homelab".into(),
            ref_name: "refs/heads/main".into(),
            before_oid: cand1.oid.clone(),
            after_oid: cand2.oid.clone(),
        })
        .unwrap();
    assert!(matches!(rc_quarantined, Decision::Quarantined { .. }));

    // Inspect the persisted defect_id + outbox rows directly in PG16.
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let defect_id: Uuid = rt.block_on(async {
        let client = cluster.connect("forge_coding_reconciler").await.unwrap();
        client
            .batch_execute(
                "SELECT pg_catalog.set_config('forge.kernel_owner', 'mission-control', false), \
                        pg_catalog.set_config('forge.kernel_boundary', 'internal', false);",
            )
            .await
            .unwrap();
        let row = client
            .query_one(
                "SELECT defect_id FROM forge_kernel.branch_defects \
                  WHERE owner_id = 'mission-control' AND culprit_oid = $1",
                &[&cand2.oid],
            )
            .await
            .unwrap();
        let outbox_subjects: Vec<String> = client
            .query(
                "SELECT subject FROM forge_kernel.outbox \
                  WHERE owner_id = 'mission-control' ORDER BY outbox_seq ASC",
                &[],
            )
            .await
            .unwrap()
            .into_iter()
            .map(|r| r.get(0))
            .collect();
        assert!(outbox_subjects.contains(&"forge.workspaces.wake".to_string()));
        assert!(outbox_subjects.contains(&"forge.guardian.rc.promoted".to_string()));
        assert!(outbox_subjects
            .contains(&forge_work::event_delivery::RELEASE_BUILD_REQUESTED_SUBJECT.to_string()));
        assert!(outbox_subjects.contains(&"forge.defects.rc.agy".to_string()));
        assert!(outbox_subjects.contains(&"forge.guardian.main.excise".to_string()));
        row.get(0)
    });

    let defect_row = store.read_defect(defect_id).unwrap().unwrap();
    assert_eq!(defect_row.culprit_oid, cand2.oid);
    assert_eq!(defect_row.author_agent, "agy");
    assert_eq!(defect_row.status, DefectStatus::Open);
    assert_eq!(defect_row.repair_attempts, 0);

    // 5. Main excises `cand2` using the `forge.guardian.main.excise` notice.
    let excised_rev = rev('4', 'b'); // new commit OID, exact tree of cand1 ('b')
    let excise_git = FnPort::new(|req: GitRequest| match req {
        GitRequest::FetchAndStage { event, .. } => Ok(GitResponse::Staged(Staged {
            source_oid: event.after_oid,
            head: cand2.clone(),
            candidate: cand2.clone(),
        })),
        GitRequest::TreeExactRevertCommit { healthy_tree, .. } => {
            assert_eq!(healthy_tree, cand1.tree);
            Ok(GitResponse::Observed(excised_rev.clone()))
        }
        GitRequest::Promote { candidate, .. } => Ok(GitResponse::Observed(candidate)),
        other => panic!("unexpected excise git request: {other:?}"),
    });
    let excise_guardian = BranchGuardian::new(
        "roachmaster/homelab",
        "homelab",
        BranchGuardianConfig::Main,
        &excise_git,
        &pass_suites,
        &store,
    );
    let excised = excise_guardian
        .evaluate_excise(ExciseNotice {
            defect_id,
            culprit_oid: cand2.oid.clone(),
            rc_healthy_oid: cand1.oid.clone(),
            rc_healthy_tree_sha: cand1.tree.clone(),
            author_agent: "agy".into(),
        })
        .unwrap();
    assert_eq!(
        excised,
        Decision::Excised {
            restored: excised_rev.clone(),
        }
    );
    let after_excise = store
        .read_anchor(BranchGuardianConfig::Main)
        .unwrap()
        .unwrap();
    assert_eq!(after_excise.healthy, excised_rev);
    assert_eq!(after_excise.last_action, "excised_rollback");

    // 6. Slice 6 Main QuarantinePrecheck: open rc defect gates feature/agy at Order 3.
    //    First repair fails Order-3 precheck (main never staged, repair_attempts -> 1);
    //    second repair passes Order-3 precheck + Order-2 and resolves the defect row.
    let repair_bad = rev('5', 'd');
    let precheck_fail_git = FnPort::new(|req: GitRequest| match req {
        GitRequest::InspectRef { event, healthy, .. } => Ok(GitResponse::Staged(Staged {
            source_oid: event.after_oid,
            head: healthy,
            candidate: repair_bad.clone(),
        })),
        other => panic!("precheck failure must never stage or mutate main: {other:?}"),
    });
    let precheck_fail_suites = FnPort::new(|verify: Verify| {
        assert_eq!(verify.order, VerificationOrder::RcExternalBrowserE2e);
        Ok(Receipt {
            verified: verify,
            outcome: Err(GateFailure {
                repro_target: "rc-smoke".into(),
                summary: "still failing order-3 precheck".into(),
                artifact_sha256: rc_fail_artifact.clone(),
            }),
        })
    });
    let precheck_fail_guardian = BranchGuardian::new(
        "roachmaster/homelab",
        "homelab",
        BranchGuardianConfig::Main,
        &precheck_fail_git,
        &precheck_fail_suites,
        &store,
    );
    let precheck_quarantined = precheck_fail_guardian
        .evaluate(BranchPublished {
            repository: "roachmaster/homelab".into(),
            ref_name: "refs/heads/feature/agy".into(),
            before_oid: excised_rev.oid.clone(),
            after_oid: repair_bad.oid.clone(),
        })
        .unwrap();
    assert!(matches!(precheck_quarantined, Decision::Quarantined { .. }));
    let after_fail_defect = store.read_defect(defect_id).unwrap().unwrap();
    assert_eq!(after_fail_defect.repair_attempts, 1);
    assert_eq!(after_fail_defect.status, DefectStatus::Open);

    let repair_good = rev('6', 'e');
    let seen_orders = Mutex::new(Vec::new());
    let precheck_pass_git = FnPort::new(|req: GitRequest| match req {
        GitRequest::InspectRef { event, healthy, .. }
        | GitRequest::FetchAndStage { event, healthy, .. } => Ok(GitResponse::Staged(Staged {
            source_oid: event.after_oid,
            head: healthy,
            candidate: repair_good.clone(),
        })),
        GitRequest::Promote { candidate, .. } => Ok(GitResponse::Observed(candidate)),
        other => panic!("unexpected precheck pass git request: {other:?}"),
    });
    let precheck_pass_suites = FnPort::new(|verify: Verify| {
        seen_orders.lock().unwrap().push(verify.order);
        Ok(Receipt {
            verified: verify,
            outcome: Ok(()),
        })
    });
    let precheck_pass_guardian = BranchGuardian::new(
        "roachmaster/homelab",
        "homelab",
        BranchGuardianConfig::Main,
        &precheck_pass_git,
        &precheck_pass_suites,
        &store,
    );
    assert_eq!(
        precheck_pass_guardian
            .evaluate(BranchPublished {
                repository: "roachmaster/homelab".into(),
                ref_name: "refs/heads/feature/agy".into(),
                before_oid: excised_rev.oid,
                after_oid: repair_good.oid.clone(),
            })
            .unwrap(),
        Decision::Promoted(repair_good.clone())
    );
    assert_eq!(
        *seen_orders.lock().unwrap(),
        vec![
            VerificationOrder::RcExternalBrowserE2e,
            VerificationOrder::MainEmbeddedE2e,
        ]
    );
    let resolved_defect = store.read_defect(defect_id).unwrap().unwrap();
    assert_eq!(resolved_defect.status, DefectStatus::Resolved);
    assert_eq!(
        resolved_defect.resolved_by_oid.as_deref(),
        Some(repair_good.oid.as_str())
    );
}

#[test]
fn kernel_enrollment_is_idempotent_with_zero_drift_and_gates_drive_packet_notify_admission() {
    if !pg16_available() {
        return;
    }
    let cluster = DisposablePostgresCluster::start().unwrap();
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();

    // 1. Fresh post-migration database has 0 principals (matches live cluster symptom).
    let initial_principals: i64 = rt.block_on(async {
        let client = cluster.connect("postgres").await.unwrap();
        client
            .query_one("SELECT count(*) FROM forge_kernel.principals", &[])
            .await
            .unwrap()
            .get(0)
    });
    assert_eq!(initial_principals, 0);

    let cfg = work_config();
    let agent_pg = PgConfig {
        host: cluster.root.display().to_string(),
        user: "forge_agent".into(),
        ..PgConfig::new("mission-control")
    };
    let service = create_drive_packet_service(&cfg, &agent_pg).unwrap();

    // 2. BEFORE enrollment: drive.packet.notify@1 is denied with 403 Unauthorized.
    let denied_cmd = decode(
        DrivePacketRoute::Notify,
        "req-before-enroll",
        &drive_packet_body("req-before-enroll", "idem-enroll-gate"),
    )
    .unwrap();
    let before_err = service
        .dispatch(DrivePacketRoute::Notify, "req-before-enroll", denied_cmd)
        .unwrap_err();
    assert!(
        matches!(before_err, DrivePacketError::Rejected { status: 403, .. }),
        "expected 403 Unauthorized before enrollment, got: {before_err:?}"
    );

    // 3. First enrollment run as forge_agent_owner populates principals, grants, frozen_policies.
    cluster
        .enroll_kernel_principals("mission-control", "homelab")
        .unwrap();
    let snapshot = || {
        rt.block_on(async {
            let client = cluster.connect("postgres").await.unwrap();
            let principals: Vec<(String, String, String, String, bool, i64)> = client
                .query(
                    "SELECT principal_id, principal_kind, owner_id, visibility_boundary, active, \
                            (extract(epoch from updated_at) * 1000000)::bigint \
                       FROM forge_kernel.principals ORDER BY principal_id",
                    &[],
                )
                .await
                .unwrap()
                .into_iter()
                .map(|r| (r.get(0), r.get(1), r.get(2), r.get(3), r.get(4), r.get(5)))
                .collect();
            let grants: Vec<(Uuid, String, String, String, String, String)> = client
                .query(
                    "SELECT grant_id, principal_id, owner_id, project_alias, capability, visibility_boundary \
                       FROM forge_kernel.capability_grants ORDER BY principal_id, capability",
                    &[],
                )
                .await
                .unwrap()
                .into_iter()
                .map(|r| (r.get(0), r.get(1), r.get(2), r.get(3), r.get(4), r.get(5)))
                .collect();
            let policies: Vec<(String, String, Value)> = client
                .query(
                    "SELECT policy_digest, policy_kind, spec \
                       FROM forge_kernel.frozen_policies ORDER BY policy_digest",
                    &[],
                )
                .await
                .unwrap()
                .into_iter()
                .map(|r| (r.get(0), r.get(1), r.get(2)))
                .collect();
            (principals, grants, policies)
        })
    };
    let first = snapshot();
    assert!(
        first.0.iter().any(|p| p.0 == "mcp.drive_packet"),
        "mcp.drive_packet must be enrolled"
    );
    assert!(
        first.0.iter().any(|p| p.0 == "forge_branch_guardian"),
        "forge_branch_guardian must be enrolled"
    );
    assert!(
        first.0.iter().any(|p| p.0 == "forge_github_observer"),
        "forge_github_observer must be enrolled"
    );
    assert!(!first.1.is_empty());
    assert!(first.2.len() >= 2);

    // 4. Second enrollment run produces ZERO drift (identical rows and updated_at timestamps).
    cluster
        .enroll_kernel_principals("mission-control", "homelab")
        .unwrap();
    let second = snapshot();
    assert_eq!(first, second, "second enrollment run must have zero drift");

    // 5. AFTER enrollment: the exact same drive.packet.notify@1 call succeeds cleanly.
    let allowed_cmd = decode(
        DrivePacketRoute::Notify,
        "req-after-enroll",
        &drive_packet_body("req-after-enroll", "idem-enroll-gate"),
    )
    .unwrap();
    let accepted = service
        .dispatch(DrivePacketRoute::Notify, "req-after-enroll", allowed_cmd)
        .unwrap();
    assert!(!accepted.replayed);
    assert_eq!(accepted.sequence, 1);
}

#[test]
fn stage_one_denial_and_merge_fact_use_production_transactions() {
    use forge_work::branch_guardian::feature_merge::{MergedMain, TransitionBlockDecision};
    use forge_work::event_delivery::{StageOneArtifactRef, WorkspacePrReady, WorkspacePvcReady};

    if !pg16_available() {
        return;
    }
    let cluster = DisposablePostgresCluster::start().unwrap();
    cluster
        .enroll_kernel_principals("mission-control", "homelab")
        .unwrap();
    let store = PgGuardianStore::new(
        PgConfig {
            host: cluster.root.display().to_string(),
            user: "forge_coding_reconciler".into(),
            ..PgConfig::new("mission-control")
        },
        "homelab",
    );
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let work_item_id = Uuid::new_v4();
    runtime
        .block_on(cluster.admin_exec(
            &[&format!(
                "INSERT INTO forge_kernel.work_items (
                 work_item_id, owner_id, project_alias, title, work_state, owner_agent,
                 candidate_commit_oid, candidate_tree_sha
             ) VALUES ('{work_item_id}', 'mission-control', 'homelab', 'Stage 1 fixture',
                       'stage1_verify', 'codex', '{}', '{}')",
                sha40('1'),
                sha40('2'),
            )],
            false,
        ))
        .unwrap();
    let ready = WorkspacePrReady {
        workspace: WorkspacePvcReady {
            owner: "mission-control".into(),
            project: "homelab".into(),
            agent: "codex".into(),
            namespace: "cicd".into(),
            claim: "forge-codex-proxy-smoke-workspace".into(),
            lease: Uuid::new_v4(),
            branch: "feature/codex".into(),
            head_sha: sha40('1'),
        },
        work_item_id,
        pr_number: 13,
        candidate_tree_sha: sha40('2'),
        unit_test_run: StageOneArtifactRef {
            locator: "artifact/unit".into(),
            sha256: "1".repeat(64),
        },
        component_test_report: StageOneArtifactRef {
            locator: "artifact/component".into(),
            sha256: "2".repeat(64),
        },
    };
    let denied_event = Uuid::new_v4();
    let decision = TransitionBlockDecision {
        transition: "feature-to-main",
        rule_id: "stage1.unit-test-run",
        policy_version: "stage1-1".into(),
        evidence_ref: ready.unit_test_run.locator.clone(),
        resolution: "Supply the exact bounded artifact identified by the digest.",
    };
    for _ in 0..2 {
        store
            .record_feature_merge_block(denied_event, &ready, &decision)
            .unwrap();
    }
    runtime.block_on(async {
        let client = cluster.connect("postgres").await.unwrap();
        let blocks: i64 = client.query_one(
            "SELECT count(*) FROM forge_kernel.transition_block_decisions WHERE work_item_id = $1",
            &[&work_item_id],
        ).await.unwrap().get(0);
        assert_eq!(blocks, 1);
    });

    let merged_event = Uuid::new_v4();
    let main = MergedMain {
        previous_oid: sha40('3'),
        revision: rev('4', '5'),
    };
    let wrong_main = MergedMain {
        previous_oid: sha40('3'),
        revision: rev('4', 'z'),
    };
    assert_eq!(
        store.record_feature_merge(merged_event, &ready, "stage1-1", &wrong_main),
        Err(GuardianError::InvalidEvent),
    );
    for _ in 0..2 {
        store
            .record_feature_merge(merged_event, &ready, "stage1-1", &main)
            .unwrap();
    }
    runtime.block_on(async {
        let client = cluster.connect("postgres").await.unwrap();
        let fact = client
            .query_one(
                "SELECT candidate_commit_oid, candidate_tree_sha, metadata->>'main_commit_oid'
             FROM forge_kernel.stage_facts WHERE work_item_id = $1 AND stage_fact = 'merged'",
                &[&work_item_id],
            )
            .await
            .unwrap();
        assert_eq!(fact.get::<_, String>(0), ready.workspace.head_sha);
        assert_eq!(fact.get::<_, String>(1), ready.candidate_tree_sha);
        assert_eq!(fact.get::<_, String>(2), main.revision.oid);
        let state = client
            .query_one(
                "SELECT work_state, version FROM forge_kernel.work_items WHERE work_item_id = $1",
                &[&work_item_id],
            )
            .await
            .unwrap();
        assert_eq!(state.get::<_, String>(0), "stage2_main");
        assert_eq!(state.get::<_, i64>(1), 2);
    });
}
