//! Slice 6 BDD scenarios exercising the real `BranchGuardian` (main, rc, release),
//! `dlq_bridge()`, `DefectConsumer`, `QuarantinePrecheck`, and `MemoryDlqStore`.

use forge_core::bridge::DispatchError;
use forge_core::ingress::{Envelope, Header};
use forge_core::io_client::IoClient;
use forge_scene::bdd::{ensure, verify, Steps};
use forge_work::branch_guardian::dlq::{
    build_defect_notification, dlq_bridge, DefectAck, DefectConsumeOutcome, DefectConsumer,
    DefectNotification, DefectRecord, DefectRepairTask, DefectStatus, DefectTier, DlqClaimRequest,
    DlqContext, DlqDestination, DlqError, DlqRequest, DlqSettleOutcome, DlqSettleReceipt,
    DlqSettleRequest, MemoryDlqStore, Uuid, CODING_WORKER_PRINCIPAL, DEFAULT_LEASE_TTL_SECS,
};
use forge_work::branch_guardian::routes::GUARDIAN_PRINCIPAL;
use forge_work::branch_guardian::{
    BranchGuardian, BranchGuardianConfig, BranchPublished, Decision, GateFailure, GitRequest,
    GitResponse, GuardianError, Notification, QualifyingReceipt, Receipt, Revision, Staged,
    StoreRequest, StoreResponse, Turn, VerificationOrder, Verify,
};
use forge_work::event_delivery::{
    DeliveryEvent, DeliveryKind, GUARDIAN_STREAM, RELEASE_BUILD_REQUESTED_SUBJECT,
};
use std::cell::RefCell;
use std::marker::PhantomData;

struct Double<Req, Res, Err, F>(F, PhantomData<fn(Req) -> Result<Res, Err>>);

impl<Req, Res, Err, F: Fn(Req) -> Result<Res, Err>> Double<Req, Res, Err, F> {
    fn new(f: F) -> Self {
        Self(f, PhantomData)
    }
}

impl<Req, Res, Err, F: Fn(Req) -> Result<Res, Err>> IoClient for Double<Req, Res, Err, F> {
    type Request = Req;
    type Response = Res;
    type Error = Err;

    fn execute(&self, request: Req) -> Result<Res, Err> {
        (self.0)(request)
    }
}

#[derive(Default)]
struct AckRecorder(RefCell<Vec<Uuid>>);

impl IoClient for &AckRecorder {
    type Request = DefectAck;
    type Response = ();
    type Error = DlqError;

    fn execute(&self, request: DefectAck) -> Result<(), DlqError> {
        self.0.borrow_mut().push(request.defect_id);
        Ok(())
    }
}

fn sha40(ch: char) -> String {
    std::iter::repeat_n(ch, 40).collect()
}

fn sha64(ch: char) -> String {
    std::iter::repeat_n(ch, 64).collect()
}

fn seed_rc_defect_record(
    defect_id: Uuid,
    turn_id: Uuid,
    culprit_oid: String,
    author: &str,
    max_attempts: u16,
) -> DefectRecord {
    DefectRecord {
        defect_id,
        owner_id: "mission-control".into(),
        project_alias: "homelab".into(),
        guardian_turn_id: turn_id,
        failed_tier: DefectTier::Rc,
        healthy_anchor_oid: sha40('a'),
        healthy_tree_sha: sha40('1'),
        culprit_oid,
        author_agent: author.into(),
        source_branch: format!("refs/heads/feature/{author}"),
        repro_target: "rc-smoke".into(),
        failure_summary: "order-3 rc-smoke failed".into(),
        failure_artifact_sha256: sha64('f'),
        status: DefectStatus::Open,
        assigned_agent: None,
        lease_token: None,
        lease_expires_at_unix_ms: None,
        repair_attempts: 0,
        max_attempts,
        no_progress_streak: 0,
        last_attempt_tree_sha: None,
        resolved_by_oid: None,
        created_at_unix_ms: 1_796_950_000_000,
    }
}

#[derive(Default)]
struct Slice6World {
    store: Option<MemoryDlqStore>,
    defect_id: Option<Uuid>,
    claimed_task: Option<DefectRepairTask>,
    precheck_decision: Option<Decision>,
    precheck_main_staged: bool,
    precheck_notices: Vec<Notification>,
    main_promoted: Option<Revision>,
    rc_promoted: Option<Revision>,
    release_promoted: Option<Revision>,
    release_notices: Vec<Notification>,
    settle_receipt: Option<DlqSettleReceipt>,
    peer_task: Option<DefectRepairTask>,
    peer_settle: Option<DlqSettleReceipt>,
    stale_err: Option<DlqError>,
    reclaimed_token: Option<Uuid>,
    original_token: Option<Uuid>,
    denied_non_worker: bool,
    rejected_mismatch: bool,
}

fn run_rc_reject_and_unfixed_repair(w: &mut Slice6World) -> Result<(), String> {
    let store = MemoryDlqStore::new("mission-control", 1_796_950_000_000);
    let healthy = Revision {
        oid: sha40('a'),
        tree: sha40('1'),
    };
    let culprit = Revision {
        oid: sha40('b'),
        tree: sha40('2'),
    };
    let rc_turn_id = Uuid::from_u128(600);
    let rc_event = BranchPublished {
        repository: "forge/homelab".into(),
        ref_name: "refs/heads/main".into(),
        before_oid: healthy.oid.clone(),
        after_oid: culprit.oid.clone(),
    };
    let rc_turn = Turn {
        id: rc_turn_id,
        healthy: healthy.clone(),
        author: "agy".into(),
        source_branch: Some("refs/heads/feature/agy".into()),
        defect_anchor: None,
        qualified: None,
        open_defect: None,
    };
    let rc_notices = RefCell::new(Vec::<Notification>::new());
    let rc_store = Double::new(|req| match req {
        StoreRequest::Claim { .. } => Ok(StoreResponse::Claimed(rc_turn.clone())),
        StoreRequest::Settle { notifications, .. } => {
            *rc_notices.borrow_mut() = notifications;
            Ok(StoreResponse::Settled)
        }
    });
    let rc_git = Double::new(|req| match req {
        GitRequest::FetchAndStage { .. } => Ok(GitResponse::Staged(Staged {
            source_oid: culprit.oid.clone(),
            head: culprit.clone(),
            candidate: culprit.clone(),
        })),
        GitRequest::CompareAndSwapReset { healthy, .. } => Ok(GitResponse::Observed(healthy)),
        other => panic!("unexpected rc git request: {other:?}"),
    });
    let rc_suite = Double::new(|verified: Verify| {
        Ok(Receipt {
            verified,
            outcome: Err(GateFailure {
                repro_target: "rc-smoke".into(),
                summary: "order-3 browser e2e failed".into(),
                artifact_sha256: sha64('f'),
            }),
        })
    });
    let rc_guardian = BranchGuardian::new(
        "forge/homelab",
        "homelab",
        BranchGuardianConfig::Rc,
        &rc_git,
        &rc_suite,
        &rc_store,
    );
    let rc_decision = rc_guardian
        .evaluate(rc_event)
        .map_err(|e| format!("rc evaluate failed: {e:?}"))?;
    ensure(
        matches!(rc_decision, Decision::Quarantined { .. }),
        "rc must quarantine failing candidate",
    )?;
    let defect_notice = rc_notices
        .borrow()
        .iter()
        .find(|n| n.stream == "FORGE_DEFECTS")
        .cloned()
        .ok_or("rc quarantine missing FORGE_DEFECTS notice")?;
    let parsed = DefectNotification::parse(&defect_notice.subject, &defect_notice.payload)
        .map_err(|e| e.to_string())?;
    store.insert(seed_rc_defect_record(
        parsed.defect_id,
        rc_turn_id,
        culprit.oid.clone(),
        "agy",
        3,
    ));

    // Author agent auto-claims the FORGE_DEFECTS notification on feature/agy and pushes an unfixed repair.
    let acks = AckRecorder::default();
    let consumer = DefectConsumer::new("agy", Some("homelab".into()), 300, &store, &acks)
        .map_err(|e| e.to_string())?;
    let DefectConsumeOutcome::Claimed {
        task,
        acknowledgment,
    } = consumer
        .consume(&defect_notice.subject, &defect_notice.payload)
        .map_err(|e| e.to_string())?
    else {
        return Err("expected author to claim defect".into());
    };
    acknowledgment.map_err(|e| e.to_string())?;
    ensure(
        task.target_branch == "refs/heads/feature/agy",
        "author repair task must target refs/heads/feature/agy",
    )?;
    let bad_repair = Revision {
        oid: sha40('c'),
        tree: sha40('3'),
    };
    consumer
        .settle_repair(
            task.defect_id,
            task.lease_token,
            bad_repair.oid.clone(),
            bad_repair.tree.clone(),
            Some("first repair attempt".into()),
        )
        .map_err(|e| e.to_string())?;

    // Main guardian receives feature/agy update, sees open Order-3 defect, runs QuarantinePrecheck (fails).
    let open = store
        .open_defect_for_branch("homelab", "refs/heads/feature/agy")
        .ok_or("expected open elevated defect")?;
    let main_turn = Turn {
        id: Uuid::from_u128(601),
        healthy: healthy.clone(),
        author: "agy".into(),
        source_branch: Some("refs/heads/feature/agy".into()),
        defect_anchor: None,
        qualified: None,
        open_defect: Some(open),
    };
    let staged_flag = RefCell::new(false);
    let precheck_notices = RefCell::new(Vec::<Notification>::new());
    let main_store = Double::new(|req| match req {
        StoreRequest::Claim { .. } => Ok(StoreResponse::Claimed(main_turn.clone())),
        StoreRequest::Settle { notifications, .. } => {
            *precheck_notices.borrow_mut() = notifications;
            store
                .record_precheck_failure(task.defect_id, Some(&bad_repair.tree))
                .map_err(|_| GuardianError::Port)?;
            Ok(StoreResponse::Settled)
        }
    });
    let main_git = Double::new(|req| match req {
        GitRequest::InspectRef { .. } => Ok(GitResponse::Staged(Staged {
            source_oid: bad_repair.oid.clone(),
            head: healthy.clone(),
            candidate: bad_repair.clone(),
        })),
        GitRequest::FetchAndStage { .. } => {
            *staged_flag.borrow_mut() = true;
            Err(GuardianError::Contract)
        }
        other => panic!("unexpected main precheck git request: {other:?}"),
    });
    let main_suite = Double::new(|verified: Verify| {
        assert_eq!(verified.order, VerificationOrder::RcExternalBrowserE2e);
        Ok(Receipt {
            verified,
            outcome: Err(GateFailure {
                repro_target: "rc-smoke".into(),
                summary: "order-3 repro still fails".into(),
                artifact_sha256: sha64('e'),
            }),
        })
    });
    let main_guardian = BranchGuardian::new(
        "forge/homelab",
        "homelab",
        BranchGuardianConfig::Main,
        &main_git,
        &main_suite,
        &main_store,
    );
    let decision = main_guardian
        .evaluate(BranchPublished {
            repository: "forge/homelab".into(),
            ref_name: "refs/heads/feature/agy".into(),
            before_oid: culprit.oid.clone(),
            after_oid: bad_repair.oid.clone(),
        })
        .map_err(|e| format!("main precheck failed: {e:?}"))?;

    w.defect_id = Some(task.defect_id);
    w.claimed_task = Some(task);
    w.precheck_decision = Some(decision);
    w.precheck_main_staged = *staged_flag.borrow();
    w.precheck_notices = precheck_notices.into_inner();
    w.store = Some(store);
    Ok(())
}

fn run_passing_repair_and_full_promotion(w: &mut Slice6World) -> Result<(), String> {
    let store = w.store.as_ref().ok_or("store missing")?.clone();
    let defect_id = w.defect_id.ok_or("defect_id missing")?;
    let healthy = Revision {
        oid: sha40('a'),
        tree: sha40('1'),
    };
    let good_feature = Revision {
        oid: sha40('d'),
        tree: sha40('4'),
    };
    let promoted_main = Revision {
        oid: sha40('e'),
        tree: good_feature.tree.clone(),
    };

    // Author re-claims after precheck re-opened the defect and pushes a passing Order-3 fix.
    let acks = AckRecorder::default();
    let consumer = DefectConsumer::new("agy", Some("homelab".into()), 300, &store, &acks)
        .map_err(|e| e.to_string())?;
    let re_notice = w
        .precheck_notices
        .first()
        .ok_or("missing re-emitted precheck notice")?;
    let DefectConsumeOutcome::Claimed {
        task,
        acknowledgment,
    } = consumer
        .consume(&re_notice.subject, &re_notice.payload)
        .map_err(|e| e.to_string())?
    else {
        return Err("expected author reclaim after precheck failure".into());
    };
    acknowledgment.map_err(|e| e.to_string())?;
    consumer
        .settle_repair(
            task.defect_id,
            task.lease_token,
            good_feature.oid.clone(),
            good_feature.tree.clone(),
            Some("fixed rc-smoke".into()),
        )
        .map_err(|e| e.to_string())?;

    // 1. Main guardian passes QuarantinePrecheck (Order 3) -> stages -> passes Order 2 -> promotes + resolves defect.
    let open = store
        .open_defect_for_branch("homelab", "refs/heads/feature/agy")
        .ok_or("expected open defect for precheck")?;
    let main_turn = Turn {
        id: Uuid::from_u128(602),
        healthy: healthy.clone(),
        author: "agy".into(),
        source_branch: Some("refs/heads/feature/agy".into()),
        defect_anchor: None,
        qualified: None,
        open_defect: Some(open),
    };
    let main_store = Double::new(|req| match req {
        StoreRequest::Claim { .. } => Ok(StoreResponse::Claimed(main_turn.clone())),
        StoreRequest::Settle {
            decision: Decision::Promoted(ref rev),
            ..
        } => {
            store
                .resolve_defect(defect_id, &rev.oid)
                .map_err(|_| GuardianError::Port)?;
            Ok(StoreResponse::Settled)
        }
        StoreRequest::Settle { .. } => Ok(StoreResponse::Settled),
    });
    let main_git = Double::new(|req| match req {
        GitRequest::InspectRef { .. } => Ok(GitResponse::Staged(Staged {
            source_oid: good_feature.oid.clone(),
            head: healthy.clone(),
            candidate: good_feature.clone(),
        })),
        GitRequest::FetchAndStage { .. } => Ok(GitResponse::Staged(Staged {
            source_oid: good_feature.oid.clone(),
            head: healthy.clone(),
            candidate: promoted_main.clone(),
        })),
        GitRequest::Promote { candidate, .. } => Ok(GitResponse::Observed(candidate)),
        other => panic!("unexpected main promote git request: {other:?}"),
    });
    let main_suite = Double::new(|verified: Verify| {
        Ok(Receipt {
            verified,
            outcome: Ok(()),
        })
    });
    let main_guardian = BranchGuardian::new(
        "forge/homelab",
        "homelab",
        BranchGuardianConfig::Main,
        &main_git,
        &main_suite,
        &main_store,
    );
    let Decision::Promoted(main_rev) = main_guardian
        .evaluate(BranchPublished {
            repository: "forge/homelab".into(),
            ref_name: "refs/heads/feature/agy".into(),
            before_oid: sha40('c'),
            after_oid: good_feature.oid.clone(),
        })
        .map_err(|e| format!("main promote failed: {e:?}"))?
    else {
        return Err("expected main promotion".into());
    };

    // 2. RC guardian promotes main_rev at Order 3.
    let rc_turn_id = Uuid::from_u128(603);
    let rc_turn = Turn {
        id: rc_turn_id,
        healthy: healthy.clone(),
        author: "agy".into(),
        source_branch: Some("refs/heads/feature/agy".into()),
        defect_anchor: None,
        qualified: None,
        open_defect: None,
    };
    let rc_store = Double::new(|req| match req {
        StoreRequest::Claim { .. } => Ok(StoreResponse::Claimed(rc_turn.clone())),
        StoreRequest::Settle { .. } => Ok(StoreResponse::Settled),
    });
    let rc_git = Double::new(|req| match req {
        GitRequest::FetchAndStage { .. } => Ok(GitResponse::Staged(Staged {
            source_oid: main_rev.oid.clone(),
            head: healthy.clone(),
            candidate: main_rev.clone(),
        })),
        GitRequest::Promote { candidate, .. } => Ok(GitResponse::Observed(candidate)),
        other => panic!("unexpected rc promote git request: {other:?}"),
    });
    let rc_suite = Double::new(|verified: Verify| {
        assert_eq!(verified.order, VerificationOrder::RcExternalBrowserE2e);
        Ok(Receipt {
            verified,
            outcome: Ok(()),
        })
    });
    let rc_guardian = BranchGuardian::new(
        "forge/homelab",
        "homelab",
        BranchGuardianConfig::Rc,
        &rc_git,
        &rc_suite,
        &rc_store,
    );
    let Decision::Promoted(rc_rev) = rc_guardian
        .evaluate(BranchPublished {
            repository: "forge/homelab".into(),
            ref_name: "refs/heads/main".into(),
            before_oid: healthy.oid.clone(),
            after_oid: main_rev.oid.clone(),
        })
        .map_err(|e| format!("rc promote failed: {e:?}"))?
    else {
        return Err("expected rc promotion".into());
    };

    // 3. Release promoter advances refs/heads/release behind the qualifying H_rc receipt.
    let rel_turn = Turn {
        id: Uuid::from_u128(604),
        healthy: healthy.clone(),
        author: "agy".into(),
        source_branch: None,
        defect_anchor: None,
        qualified: Some(QualifyingReceipt {
            turn_id: rc_turn_id,
            candidate: rc_rev.clone(),
        }),
        open_defect: None,
    };
    let rel_notices = RefCell::new(Vec::<Notification>::new());
    let rel_store = Double::new(|req| match req {
        StoreRequest::Claim { .. } => Ok(StoreResponse::Claimed(rel_turn.clone())),
        StoreRequest::Settle { notifications, .. } => {
            *rel_notices.borrow_mut() = notifications;
            Ok(StoreResponse::Settled)
        }
    });
    let rel_git = Double::new(|req| match req {
        GitRequest::InspectRef { .. } => Ok(GitResponse::Staged(Staged {
            source_oid: rc_rev.oid.clone(),
            head: healthy.clone(),
            candidate: rc_rev.clone(),
        })),
        GitRequest::Promote { candidate, .. } => Ok(GitResponse::Observed(candidate)),
        other => panic!("unexpected release git request: {other:?}"),
    });
    let rel_suite = Double::new(|_: Verify| panic!("release must not run suites"));
    let release_guardian = BranchGuardian::new(
        "forge/homelab",
        "homelab",
        BranchGuardianConfig::Release,
        &rel_git,
        &rel_suite,
        &rel_store,
    );
    let Decision::Promoted(rel_rev) = release_guardian
        .evaluate(BranchPublished {
            repository: "forge/homelab".into(),
            ref_name: "refs/heads/rc".into(),
            before_oid: healthy.oid.clone(),
            after_oid: rc_rev.oid.clone(),
        })
        .map_err(|e| format!("release promote failed: {e:?}"))?
    else {
        return Err("expected release promotion".into());
    };

    w.main_promoted = Some(main_rev);
    w.rc_promoted = Some(rc_rev);
    w.release_promoted = Some(rel_rev);
    w.release_notices = rel_notices.into_inner();
    Ok(())
}

#[test]
fn branch_guardian_slice6_lifecycle() {
    let steps = Steps::<Slice6World>::new()
        .given(
            "the branch guardians and defect queue can coordinate an Order 3 failure on rc",
            |_, _| Ok(()),
        )
        .when(
            "rc rejects a promoted commit and the author claims the defect and submits an unfixed repair",
            |w, _| run_rc_reject_and_unfixed_repair(w),
        )
        .then(
            "main quarantines the unfixed repair in precheck without staging and re-emits the defect",
            |w, _| {
                ensure(
                    matches!(w.precheck_decision, Some(Decision::Quarantined { .. })),
                    "expected QuarantinePrecheck failure to quarantine",
                )?;
                ensure(
                    !w.precheck_main_staged,
                    "main ref must remain untouched when precheck fails",
                )?;
                ensure(
                    w.precheck_notices.len() == 1
                        && w.precheck_notices[0].stream == "FORGE_DEFECTS"
                        && w.precheck_notices[0].subject == "forge.defects.rc.agy",
                    format!("unexpected precheck notices: {:?}", w.precheck_notices),
                )
            },
        )
        .when(
            "the author submits a passing Order 3 repair and the branch promotes through main, rc, and release",
            |w, _| run_passing_repair_and_full_promotion(w),
        )
        .then(
            "main resolves the defect and release advances to the verified revision with a ready event",
            |w, _| {
                let store = w.store.as_ref().ok_or("store missing")?;
                let defect_id = w.defect_id.ok_or("defect_id missing")?;
                let row = store.get(defect_id).ok_or("defect row missing")?;
                ensure(
                    row.status == DefectStatus::Resolved,
                    format!("expected resolved defect, got {:?}", row.status),
                )?;
                let rel_rev = w
                    .release_promoted
                    .as_ref()
                    .ok_or("release promotion missing")?;
                ensure(
                    w.main_promoted.is_some()
                        && w.rc_promoted == w.main_promoted
                        && w.release_promoted == w.rc_promoted,
                    "main -> rc -> release promotions must match verified revision",
                )?;
                ensure(
                    w.release_notices.len() == 1
                        && w.release_notices[0].stream == GUARDIAN_STREAM
                        && w.release_notices[0].subject == RELEASE_BUILD_REQUESTED_SUBJECT,
                    format!("unexpected release notices: {:?}", w.release_notices),
                )?;
                let delivered = DeliveryEvent::from_payload(&w.release_notices[0].payload)
                    .map_err(|e| format!("invalid release build request payload: {e}"))?;
                ensure(
                    delivered.schema_version == 1 && !delivered.event_id.is_nil(),
                    format!("invalid release build request envelope: {delivered:?}"),
                )?;
                match delivered.kind {
                    DeliveryKind::ReleaseBuildRequested(request) => ensure(
                        request.candidate_oid == rel_rev.oid
                            && request.candidate_tree_sha == rel_rev.tree
                            && request.receipt_turn_id == Uuid::from_u128(603),
                        format!("unexpected release build request payload: {request:?}"),
                    ),
                    other => Err(format!("expected ReleaseBuildRequested, got {other:?}")),
                }
            },
        )
        .given(
            "the defect queue can lease an open Order 3 defect to its author agent",
            |w, _| {
                let defect_id = Uuid::from_u128(701);
                let store = MemoryDlqStore::new("mission-control", 1_796_950_000_000);
                let mut defect = seed_rc_defect_record(
                    defect_id,
                    Uuid::from_u128(700),
                    sha40('b'),
                    "agy",
                    2,
                );
                defect.repair_attempts = 1;
                store.insert(defect);
                w.defect_id = Some(defect_id);
                w.store = Some(store);
                Ok(())
            },
        )
        .when(
            "the author exhausts its repair budget and settles the defect as spent",
            |w, _| {
                let store = w.store.as_ref().ok_or("store missing")?;
                let defect_id = w.defect_id.ok_or("defect_id missing")?;
                let acks = AckRecorder::default();
                let agy = DefectConsumer::new("agy", Some("homelab".into()), 300, store, &acks)
                    .map_err(|e| e.to_string())?;
                let notice = build_defect_notification(
                    defect_id,
                    DefectTier::Rc,
                    "agy",
                    &sha40('b'),
                    &sha40('a'),
                    "refs/heads/feature/agy",
                    "rc-smoke",
                    &sha64('f'),
                    1,
                )
                .map_err(|e| e.to_string())?;
                let DefectConsumeOutcome::Claimed { task, .. } = agy
                    .consume(&notice.subject, &notice.payload)
                    .map_err(|e| e.to_string())?
                else {
                    return Err("expected author claim".into());
                };
                let receipt = agy
                    .settle_budget_spent(
                        defect_id,
                        task.lease_token,
                        Some(sha40('9')),
                        "budget spent after order-3 repro failures",
                    )
                    .map_err(|e| e.to_string())?;
                w.settle_receipt = Some(receipt);
                Ok(())
            },
        )
        .then(
            "the defect enters the unclaimed pool and emits a wakeup on the unclaimed subject",
            |w, _| {
                let receipt = w.settle_receipt.as_ref().ok_or("receipt missing")?;
                ensure(
                    receipt.status == DefectStatus::UnclaimedPool,
                    format!("expected unclaimed_pool, got {:?}", receipt.status),
                )?;
                let notice = receipt
                    .notification
                    .as_ref()
                    .ok_or("expected unclaimed notification")?;
                ensure(
                    notice.stream == "FORGE_DEFECTS"
                        && notice.subject == "forge.defects.rc.unclaimed",
                    format!("unexpected unclaimed notice: {notice:?}"),
                )
            },
        )
        .when(
            "a peer agent consumes the unclaimed notification and records a repair commit",
            |w, _| {
                let store = w.store.as_ref().ok_or("store missing")?;
                let notice = w
                    .settle_receipt
                    .as_ref()
                    .and_then(|r| r.notification.as_ref())
                    .ok_or("missing unclaimed notice")?;
                let acks = AckRecorder::default();
                let grok = DefectConsumer::new("grok", Some("homelab".into()), 300, store, &acks)
                    .map_err(|e| e.to_string())?;
                let DefectConsumeOutcome::Claimed {
                    task,
                    acknowledgment,
                } = grok
                    .consume(&notice.subject, &notice.payload)
                    .map_err(|e| e.to_string())?
                else {
                    return Err("expected grok to claim from unclaimed_pool".into());
                };
                acknowledgment.map_err(|e| e.to_string())?;
                let peer_settle = grok
                    .settle_repair(
                        task.defect_id,
                        task.lease_token,
                        sha40('d'),
                        sha40('6'),
                        Some("grok repaired order-3 defect".into()),
                    )
                    .map_err(|e| e.to_string())?;
                w.peer_task = Some(task);
                w.peer_settle = Some(peer_settle);
                Ok(())
            },
        )
        .then(
            "the peer receives a repair task on its own feature branch and moves the defect to high-order verification",
            |w, _| {
                let task = w.peer_task.as_ref().ok_or("peer task missing")?;
                let settle = w.peer_settle.as_ref().ok_or("peer settle missing")?;
                let store = w.store.as_ref().ok_or("store missing")?;
                ensure(
                    task.target_branch == "refs/heads/feature/grok"
                        && task.assigned_agent == "grok"
                        && settle.status == DefectStatus::VerifyingHighOrder,
                    format!("unexpected peer repair state: task={task:?}, settle={settle:?}"),
                )?;
                ensure(
                    store
                        .open_defect_for_branch("homelab", "refs/heads/feature/grok")
                        .is_some(),
                    "peer repair branch must remain gated by QuarantinePrecheck until resolved",
                )
            },
        )
        .given(
            "the defect queue can enforce time-bound leases on claimed defects",
            |w, _| {
                let defect_id = Uuid::from_u128(801);
                let store = MemoryDlqStore::new("mission-control", 1_796_950_000_000);
                store.insert(seed_rc_defect_record(
                    defect_id,
                    Uuid::from_u128(800),
                    sha40('b'),
                    "agy",
                    3,
                ));
                w.defect_id = Some(defect_id);
                w.store = Some(store);
                Ok(())
            },
        )
        .when(
            "the lease expires before the claiming agent settles its repair",
            |w, _| {
                let store = w.store.as_ref().ok_or("store missing")?;
                let defect_id = w.defect_id.ok_or("defect_id missing")?;
                let acks = AckRecorder::default();
                let agy = DefectConsumer::new("agy", Some("homelab".into()), 60, store, &acks)
                    .map_err(|e| e.to_string())?;
                let first = agy
                    .claim_next()
                    .map_err(|e| e.to_string())?
                    .ok_or("expected initial claim")?;
                w.original_token = Some(first.lease_token);
                store.advance_ms(65_000);
                w.stale_err = agy
                    .settle_repair(defect_id, first.lease_token, sha40('c'), sha40('3'), None)
                    .err();
                let reclaimed = agy
                    .claim_next()
                    .map_err(|e| e.to_string())?
                    .ok_or("expected reclaim after expiry")?;
                w.reclaimed_token = Some(reclaimed.lease_token);
                Ok(())
            },
        )
        .then(
            "the stale lease token is refused and a fresh claim issues a new lease",
            |w, _| {
                ensure(
                    matches!(w.stale_err, Some(DlqError::LeaseExpired(_))),
                    format!("expected LeaseExpired, got {:?}", w.stale_err),
                )?;
                ensure(
                    w.reclaimed_token.is_some() && w.reclaimed_token != w.original_token,
                    "reclaim must issue a distinct lease token",
                )
            },
        )
        .given(
            "the defect queue bridge can enforce coding-worker admission and route agreement",
            |w, _| {
                w.store = Some(MemoryDlqStore::new("mission-control", 1_796_950_000_000));
                Ok(())
            },
        )
        .when(
            "a non-worker principal or mismatched settle payload arrives on the claim route",
            |w, _| {
                let store = w.store.as_ref().ok_or("store missing")?;
                let bridge = dlq_bridge().map_err(|e| format!("{e:?}"))?;
                let claim_env = Envelope::new(
                    Header::new(DlqDestination::Claim.route(), "corr-denied").unwrap(),
                    DlqRequest::Claim(DlqClaimRequest {
                        agent: "agy".into(),
                        project_alias: Some("homelab".into()),
                        defect_id: None,
                        lease_ttl_secs: DEFAULT_LEASE_TTL_SECS,
                    }),
                );
                w.denied_non_worker = matches!(
                    bridge.dispatch(
                        claim_env,
                        &DlqContext {
                            principal: GUARDIAN_PRINCIPAL,
                            store,
                        },
                    ),
                    Err(DispatchError::Admission(_))
                );
                let mismatch_env = Envelope::new(
                    Header::new(DlqDestination::Claim.route(), "corr-mismatch").unwrap(),
                    DlqRequest::Settle(DlqSettleRequest {
                        defect_id: Uuid::from_u128(999),
                        lease_token: Uuid::from_u128(998),
                        agent: "agy".into(),
                        outcome: DlqSettleOutcome::EscalateBudgetSpent {
                            attempt_tree_sha: None,
                            summary: "mismatched route".into(),
                        },
                    }),
                );
                w.rejected_mismatch = matches!(
                    bridge.dispatch(
                        mismatch_env,
                        &DlqContext {
                            principal: CODING_WORKER_PRINCIPAL,
                            store,
                        },
                    ),
                    Err(DispatchError::PayloadMismatch(_))
                );
                Ok(())
            },
        )
        .then(
            "admission or payload validation rejects the envelope with zero store mutations",
            |w, _| {
                let store = w.store.as_ref().ok_or("store missing")?;
                ensure(
                    w.denied_non_worker && w.rejected_mismatch && store.outbox().is_empty(),
                    format!(
                        "denied={}, mismatch={}, outbox={}",
                        w.denied_non_worker,
                        w.rejected_mismatch,
                        store.outbox().len()
                    ),
                )
            },
        );

    let report = verify(
        include_str!("../features/branch_guardian_slice6.feature"),
        &steps,
    )
    .unwrap_or_else(|errors| panic!("branch_guardian_slice6.feature failed:\n{errors}"));
    assert_eq!(report.scenarios, 4);
}
