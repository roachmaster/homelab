use super::turn_fixture::{evaluate_publication, Double};
use super::*;

#[test]
fn branch_guardian_publication_passes_and_wakes_workspaces() {
    evaluate_publication(true);
}

#[test]
fn branch_guardian_publication_fails_and_restores_the_healthy_tree() {
    evaluate_publication(false);
}

#[test]
fn branch_guardian_turn_destinations_reject_invalid_headers_and_principals() {
    use routes::{turn_bridge, TurnContext, TurnDestination, GUARDIAN_PRINCIPAL};

    let calls = std::cell::Cell::new(0);
    let store = Double::new(|_| {
        calls.set(calls.get() + 1);
        Ok(StoreResponse::Settled)
    });
    let bridge = turn_bridge().unwrap();
    let request = StoreRequest::Claim {
        config: BranchGuardianConfig::Main,
        event: BranchPublished {
            repository: "forge/homelab".into(),
            ref_name: "refs/heads/feature/codex".into(),
            before_oid: "a".repeat(40),
            after_oid: "b".repeat(40),
        },
    };
    let claim = TurnDestination::Claim.route();
    let settle = TurnDestination::Settle.route();
    let dispatch = |route, principal| {
        bridge.dispatch(
            Envelope::new(Header::new(route, "test").unwrap(), request.clone()),
            &TurnContext {
                principal,
                store: &store,
            },
        )
    };
    assert!(matches!(
        dispatch(claim.clone(), "forge_coding_worker"),
        Err(DispatchError::Admission(_))
    ));
    assert!(matches!(
        dispatch(settle, GUARDIAN_PRINCIPAL),
        Err(DispatchError::PayloadMismatch(_))
    ));
    let unknown = forge_core::ingress::RouteKey::new(claim.destination(), 2).unwrap();
    assert!(matches!(
        dispatch(unknown, GUARDIAN_PRINCIPAL),
        Err(DispatchError::UnknownRoute(_))
    ));
    assert_eq!(calls.get(), 0);
    assert!(dispatch(claim, GUARDIAN_PRINCIPAL).is_ok());
    assert_eq!(calls.get(), 1);
}

#[cfg(feature = "worker")]
#[test]
fn branch_guardian_git_rollback_object_has_exact_tree_and_parent() {
    use forge_clients::git::GitClient;

    struct Scratch(std::path::PathBuf);

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    let scratch =
        Scratch(std::env::temp_dir().join(format!("forge-guardian-{}", uuid::Uuid::new_v4())));
    std::fs::create_dir(&scratch.0).unwrap();
    let git = GitClient::default();
    let run = |args: &[&str]| {
        String::from_utf8(git.run_bytes(&scratch.0, args).unwrap())
            .unwrap()
            .trim()
            .to_owned()
    };
    run(&["init", "--object-format=sha1"]);
    std::fs::write(scratch.0.join("fixture"), "healthy").unwrap();
    run(&["add", "fixture"]);
    let healthy = run(&["write-tree"]);
    std::fs::write(scratch.0.join("fixture"), "broken").unwrap();
    run(&["add", "fixture"]);
    let broken = run(&["write-tree"]);
    let head = run(&[
        "-c",
        "user.name=Fixture",
        "-c",
        "user.email=fixture@localhost",
        "commit-tree",
        &broken,
        "-m",
        "fixture",
    ]);
    let restored =
        git_objects::tree_exact_revert_commit(&git, &scratch.0, &head, &healthy).unwrap();
    assert_ne!(healthy, broken);
    assert_eq!(
        run(&["rev-parse", &format!("{}^{{tree}}", restored.oid)]),
        healthy
    );
    assert_eq!(run(&["rev-parse", &format!("{}^", restored.oid)]), head);
}

#[test]
fn branch_guardian_rc_promotes_after_order3_verification() {
    let decision = super::tier_fixture::evaluate_rc(true);
    assert!(matches!(decision, Decision::Promoted(_)));
}

#[test]
fn branch_guardian_rc_resets_and_emits_defect_and_excise() {
    let decision = super::tier_fixture::evaluate_rc(false);
    assert!(matches!(decision, Decision::Quarantined { .. }));
}

#[test]
fn branch_guardian_main_excises_a_tip_culprit() {
    let decision = super::tier_fixture::evaluate_excise_tip();
    assert!(matches!(decision, Decision::Excised { .. }));
}

#[test]
fn branch_guardian_release_promotes_behind_a_qualifying_receipt() {
    let qualified = QualifyingReceipt {
        turn_id: uuid::Uuid::from_u128(7),
        candidate: Revision {
            oid: "c".repeat(40),
            tree: "2".repeat(40),
        },
    };
    let decision = super::tier_fixture::evaluate_release(Some(qualified));
    assert!(matches!(decision, Decision::Promoted(_)));
}

#[test]
fn branch_guardian_release_refuses_without_a_receipt() {
    let decision = super::tier_fixture::evaluate_release(None);
    assert_eq!(
        decision,
        Decision::Refused {
            reason: RefusalReason::NoQualifyingReceipt
        }
    );
}

#[test]
fn branch_guardian_release_refuses_a_mismatched_receipt() {
    let other = QualifyingReceipt {
        turn_id: uuid::Uuid::from_u128(7),
        candidate: Revision {
            oid: "9".repeat(40),
            tree: "9".repeat(40),
        },
    };
    let decision = super::tier_fixture::evaluate_release(Some(other));
    assert_eq!(
        decision,
        Decision::Refused {
            reason: RefusalReason::ReceiptMismatch
        }
    );
}

#[test]
fn branch_guardian_rc_refuses_an_unattributed_claim() {
    let result = super::tier_fixture::evaluate_rc_unattributed();
    assert_eq!(result, Err(GuardianError::Contract));
}

#[test]
fn branch_guardian_excise_refuses_an_anchor_mismatch() {
    let result = super::tier_fixture::evaluate_excise_anchor_mismatch();
    assert_eq!(result, Err(GuardianError::Contract));
}

#[test]
fn branch_guardian_main_quarantine_precheck_blocks_before_staging_and_reemits_defect() {
    use std::cell::RefCell;

    let defect_id = uuid::Uuid::from_u128(61);
    let healthy = Revision {
        oid: "a".repeat(40),
        tree: "1".repeat(40),
    };
    let candidate = Revision {
        oid: "b".repeat(40),
        tree: "2".repeat(40),
    };
    let event = BranchPublished {
        repository: "forge/homelab".into(),
        ref_name: "refs/heads/feature/agy".into(),
        before_oid: "a".repeat(40),
        after_oid: candidate.oid.clone(),
    };
    let failure = GateFailure {
        repro_target: "rc-smoke".into(),
        summary: "order-3 rc-smoke still reproduces defect".into(),
        artifact_sha256: "e".repeat(64),
    };
    let turn = Turn {
        id: uuid::Uuid::from_u128(62),
        healthy: healthy.clone(),
        author: "agy".to_owned(),
        source_branch: Some("refs/heads/feature/agy".to_owned()),
        defect_anchor: None,
        qualified: None,
        open_defect: Some(OpenDefect {
            defect_id,
            required_order: VerificationOrder::RcExternalBrowserE2e,
            repair_attempts: 0,
            max_attempts: 3,
            culprit_oid: "9".repeat(40),
            repro_target: "rc-smoke".into(),
        }),
    };
    let effects = RefCell::new(Vec::new());
    let store = Double::new(|request| match request {
        StoreRequest::Claim { .. } => {
            effects.borrow_mut().push("claim");
            Ok(StoreResponse::Claimed(turn.clone()))
        }
        StoreRequest::Settle {
            decision,
            notifications,
            ..
        } => {
            assert_eq!(
                decision,
                Decision::Quarantined {
                    restored: healthy.clone(),
                    failure: failure.clone(),
                }
            );
            assert_eq!(notifications.len(), 1);
            assert_eq!(notifications[0].stream, "FORGE_DEFECTS");
            assert_eq!(notifications[0].subject, "forge.defects.rc.agy");
            let payload: serde_json::Value =
                serde_json::from_slice(&notifications[0].payload).unwrap();
            assert_eq!(payload["defect_id"], defect_id.to_string());
            assert_eq!(payload["repair_attempts"], 1);
            assert_eq!(payload["attempt_remaining"], 2);
            assert_eq!(payload["status"], "open");
            effects.borrow_mut().push("settle");
            Ok(StoreResponse::Settled)
        }
    });
    let git = Double::new(|request| match request {
        GitRequest::InspectRef { config, .. } => {
            assert_eq!(config, BranchGuardianConfig::Main);
            effects.borrow_mut().push("inspect");
            Ok(GitResponse::Staged(Staged {
                source_oid: candidate.oid.clone(),
                head: healthy.clone(),
                candidate: candidate.clone(),
            }))
        }
        other => panic!("precheck failure must never mutate refs/heads/main: {other:?}"),
    });
    let suite = Double::new(|verified: Verify| {
        assert_eq!(verified.candidate, candidate);
        assert_eq!(verified.order, VerificationOrder::RcExternalBrowserE2e);
        effects.borrow_mut().push("precheck-order3");
        Ok(Receipt {
            verified,
            outcome: Err(failure.clone()),
        })
    });
    let guardian = BranchGuardian::new(
        "forge/homelab",
        "homelab",
        BranchGuardianConfig::Main,
        &git,
        &suite,
        &store,
    );
    let decision = guardian.evaluate(event).unwrap();
    assert!(matches!(decision, Decision::Quarantined { .. }));
    assert_eq!(
        *effects.borrow(),
        ["claim", "inspect", "precheck-order3", "settle"]
    );
}

#[test]
fn branch_guardian_main_quarantine_precheck_escalates_spent_budget_to_unclaimed_pool() {
    use std::cell::RefCell;

    let defect_id = uuid::Uuid::from_u128(63);
    let healthy = Revision {
        oid: "a".repeat(40),
        tree: "1".repeat(40),
    };
    let candidate = Revision {
        oid: "b".repeat(40),
        tree: "2".repeat(40),
    };
    let event = BranchPublished {
        repository: "forge/homelab".into(),
        ref_name: "refs/heads/feature/agy".into(),
        before_oid: "a".repeat(40),
        after_oid: candidate.oid.clone(),
    };
    let failure = GateFailure {
        repro_target: "rc-smoke".into(),
        summary: "final attempt failed order-3 rc-smoke".into(),
        artifact_sha256: "e".repeat(64),
    };
    let turn = Turn {
        id: uuid::Uuid::from_u128(64),
        healthy: healthy.clone(),
        author: "agy".to_owned(),
        source_branch: Some("refs/heads/feature/agy".to_owned()),
        defect_anchor: None,
        qualified: None,
        open_defect: Some(OpenDefect {
            defect_id,
            required_order: VerificationOrder::RcExternalBrowserE2e,
            repair_attempts: 2,
            max_attempts: 3,
            culprit_oid: "9".repeat(40),
            repro_target: "rc-smoke".into(),
        }),
    };
    let observed_subject = RefCell::new(String::new());
    let store = Double::new(|request| match request {
        StoreRequest::Claim { .. } => Ok(StoreResponse::Claimed(turn.clone())),
        StoreRequest::Settle { notifications, .. } => {
            assert_eq!(notifications.len(), 1);
            assert_eq!(notifications[0].stream, "FORGE_DEFECTS");
            *observed_subject.borrow_mut() = notifications[0].subject.clone();
            let payload: serde_json::Value =
                serde_json::from_slice(&notifications[0].payload).unwrap();
            assert_eq!(payload["repair_attempts"], 3);
            assert_eq!(payload["attempt_remaining"], 0);
            assert_eq!(payload["status"], "unclaimed_pool");
            Ok(StoreResponse::Settled)
        }
    });
    let git = Double::new(|request| match request {
        GitRequest::InspectRef { .. } => Ok(GitResponse::Staged(Staged {
            source_oid: candidate.oid.clone(),
            head: healthy.clone(),
            candidate: candidate.clone(),
        })),
        other => panic!("precheck failure must never touch main: {other:?}"),
    });
    let suite = Double::new(|verified: Verify| {
        assert_eq!(verified.order, VerificationOrder::RcExternalBrowserE2e);
        Ok(Receipt {
            verified,
            outcome: Err(failure.clone()),
        })
    });
    let guardian = BranchGuardian::new(
        "forge/homelab",
        "homelab",
        BranchGuardianConfig::Main,
        &git,
        &suite,
        &store,
    );
    let decision = guardian.evaluate(event).unwrap();
    assert!(matches!(decision, Decision::Quarantined { .. }));
    assert_eq!(*observed_subject.borrow(), "forge.defects.rc.unclaimed");
}

#[test]
fn branch_guardian_main_quarantine_precheck_pass_proceeds_to_stage_verify_and_promote() {
    verify_main_quarantine_precheck_binding(false);
}

#[test]
fn branch_guardian_refuses_a_staged_tree_without_its_own_precheck() {
    verify_main_quarantine_precheck_binding(true);
}

fn verify_main_quarantine_precheck_binding(change_tree: bool) {
    use std::cell::RefCell;

    let defect_id = uuid::Uuid::from_u128(65);
    let healthy = Revision {
        oid: "a".repeat(40),
        tree: "1".repeat(40),
    };
    let feature_tip = Revision {
        oid: "b".repeat(40),
        tree: "2".repeat(40),
    };
    let staged_main = Revision {
        oid: "c".repeat(40),
        tree: if change_tree { "3" } else { "2" }.repeat(40),
    };
    let event = BranchPublished {
        repository: "forge/homelab".into(),
        ref_name: "refs/heads/feature/agy".into(),
        before_oid: "a".repeat(40),
        after_oid: feature_tip.oid.clone(),
    };
    let turn = Turn {
        id: uuid::Uuid::from_u128(66),
        healthy: healthy.clone(),
        author: "agy".to_owned(),
        source_branch: Some("refs/heads/feature/agy".to_owned()),
        defect_anchor: None,
        qualified: None,
        open_defect: Some(OpenDefect {
            defect_id,
            required_order: VerificationOrder::RcExternalBrowserE2e,
            repair_attempts: 1,
            max_attempts: 3,
            culprit_oid: "9".repeat(40),
            repro_target: "rc-smoke".into(),
        }),
    };
    let expected_decision = if change_tree {
        Decision::Refused {
            reason: RefusalReason::ReceiptMismatch,
        }
    } else {
        Decision::Promoted(staged_main.clone())
    };
    let effects = RefCell::new(Vec::new());
    let store = Double::new(|request| match request {
        StoreRequest::Claim { .. } => {
            effects.borrow_mut().push("claim");
            Ok(StoreResponse::Claimed(turn.clone()))
        }
        StoreRequest::Settle {
            turn: settled_turn,
            decision,
            notifications,
            ..
        } => {
            assert_eq!(settled_turn.open_defect, turn.open_defect);
            assert_eq!(decision, expected_decision);
            if change_tree {
                assert!(notifications.is_empty());
            } else {
                assert_eq!(notifications.len(), 1);
                assert_eq!(notifications[0].stream, "FORGE_WORKSPACES");
            }
            effects.borrow_mut().push("settle");
            Ok(StoreResponse::Settled)
        }
    });
    let git = Double::new(|request| match request {
        GitRequest::InspectRef { .. } => {
            effects.borrow_mut().push("inspect");
            Ok(GitResponse::Staged(Staged {
                source_oid: feature_tip.oid.clone(),
                head: healthy.clone(),
                candidate: feature_tip.clone(),
            }))
        }
        GitRequest::FetchAndStage { .. } => {
            effects.borrow_mut().push("stage");
            Ok(GitResponse::Staged(Staged {
                source_oid: feature_tip.oid.clone(),
                head: healthy.clone(),
                candidate: staged_main.clone(),
            }))
        }
        GitRequest::Promote {
            expected,
            candidate,
        } => {
            assert_eq!(expected, healthy);
            assert_eq!(candidate, staged_main);
            effects.borrow_mut().push("promote");
            Ok(GitResponse::Observed(candidate))
        }
        other => panic!("unexpected git request: {other:?}"),
    });
    let suite = Double::new(|verified: Verify| {
        match verified.order {
            VerificationOrder::RcExternalBrowserE2e => {
                assert_eq!(verified.candidate, feature_tip);
                effects.borrow_mut().push("precheck-order3");
            }
            VerificationOrder::MainEmbeddedE2e => {
                assert_eq!(verified.candidate, staged_main);
                effects.borrow_mut().push("verify-order2");
            }
            other => panic!("unexpected verification order: {other:?}"),
        }
        Ok(Receipt {
            verified,
            outcome: Ok(()),
        })
    });
    let guardian = BranchGuardian::new(
        "forge/homelab",
        "homelab",
        BranchGuardianConfig::Main,
        &git,
        &suite,
        &store,
    );
    let decision = guardian.evaluate(event).unwrap();
    assert_eq!(decision, expected_decision);
    if change_tree {
        assert_eq!(
            *effects.borrow(),
            ["claim", "inspect", "precheck-order3", "stage", "settle"]
        );
        return;
    }
    assert_eq!(
        *effects.borrow(),
        [
            "claim",
            "inspect",
            "precheck-order3",
            "stage",
            "verify-order2",
            "promote",
            "settle"
        ]
    );
}

#[test]
fn defect_dlq_bridge_enforces_principal_route_and_payload_agreement() {
    use dlq::{
        dlq_bridge, DlqClaimRequest, DlqContext, DlqDestination, DlqRequest, MemoryDlqStore,
        CODING_WORKER_PRINCIPAL, DEFAULT_LEASE_TTL_SECS,
    };

    let store = MemoryDlqStore::new("mission-control", 1_796_950_000_000);
    let bridge = dlq_bridge().unwrap();
    let claim_req = DlqRequest::Claim(DlqClaimRequest {
        agent: "agy".into(),
        project_alias: Some("homelab".into()),
        defect_id: None,
        lease_ttl_secs: DEFAULT_LEASE_TTL_SECS,
    });
    let dispatch = |route, principal| {
        bridge.dispatch(
            Envelope::new(Header::new(route, "corr-1").unwrap(), claim_req.clone()),
            &DlqContext {
                principal,
                store: &store,
            },
        )
    };
    assert!(matches!(
        dispatch(DlqDestination::Claim.route(), routes::GUARDIAN_PRINCIPAL),
        Err(DispatchError::Admission(_))
    ));
    assert!(matches!(
        dispatch(DlqDestination::Settle.route(), CODING_WORKER_PRINCIPAL),
        Err(DispatchError::PayloadMismatch(_))
    ));
    let bad_version = forge_core::ingress::RouteKey::new("defect.dlq.claim", 2).unwrap();
    assert!(matches!(
        dispatch(bad_version, CODING_WORKER_PRINCIPAL),
        Err(DispatchError::UnknownRoute(_))
    ));
    assert!(dispatch(DlqDestination::Claim.route(), CODING_WORKER_PRINCIPAL).is_ok());
}

#[test]
fn defect_consumer_claims_on_agent_branch_and_escalates_spent_budget_to_unclaimed_pool() {
    use dlq::{
        build_defect_notification, DefectAck, DefectConsumeOutcome, DefectConsumer, DefectRecord,
        DefectStatus, DefectTier, DlqError, MemoryDlqStore,
    };
    use std::cell::RefCell;

    struct AckDouble(RefCell<Vec<uuid::Uuid>>);
    impl forge_core::io_client::IoClient for &AckDouble {
        type Request = DefectAck;
        type Response = ();
        type Error = DlqError;
        fn execute(&self, req: DefectAck) -> Result<(), DlqError> {
            self.0.borrow_mut().push(req.defect_id);
            Ok(())
        }
    }

    let defect_id = uuid::Uuid::from_u128(77);
    let store = MemoryDlqStore::new("mission-control", 1_796_950_000_000);
    store.insert(DefectRecord {
        defect_id,
        owner_id: "mission-control".into(),
        project_alias: "homelab".into(),
        guardian_turn_id: uuid::Uuid::from_u128(70),
        failed_tier: DefectTier::Rc,
        healthy_anchor_oid: "a".repeat(40),
        healthy_tree_sha: "1".repeat(40),
        culprit_oid: "b".repeat(40),
        author_agent: "agy".into(),
        source_branch: "refs/heads/feature/agy".into(),
        repro_target: "rc-smoke".into(),
        failure_summary: "order-3 regression".into(),
        failure_artifact_sha256: "f".repeat(64),
        status: DefectStatus::Open,
        assigned_agent: None,
        lease_token: None,
        lease_expires_at_unix_ms: None,
        repair_attempts: 1,
        max_attempts: 2,
        no_progress_streak: 0,
        last_attempt_tree_sha: None,
        resolved_by_oid: None,
        created_at_unix_ms: 1_796_950_000_000,
    });

    let notice = build_defect_notification(
        defect_id,
        DefectTier::Rc,
        "agy",
        &"b".repeat(40),
        &"a".repeat(40),
        "refs/heads/feature/agy",
        "rc-smoke",
        &"f".repeat(64),
        1,
    )
    .unwrap();

    // Another agent cannot consume agy's private subject.
    let grok_acks = AckDouble(RefCell::new(Vec::new()));
    let grok =
        DefectConsumer::new("grok", Some("homelab".into()), 300, &store, &grok_acks).unwrap();
    assert!(matches!(
        grok.consume(&notice.subject, &notice.payload),
        Err(DlqError::Denied(_))
    ));
    assert!(grok_acks.0.borrow().is_empty());

    // Author agent consumes and receives a repair task on refs/heads/feature/agy.
    let agy_acks = AckDouble(RefCell::new(Vec::new()));
    let agy = DefectConsumer::new("agy", Some("homelab".into()), 300, &store, &agy_acks).unwrap();
    let DefectConsumeOutcome::Claimed {
        task,
        acknowledgment,
    } = agy.consume(&notice.subject, &notice.payload).unwrap()
    else {
        panic!("expected claimed outcome");
    };
    acknowledgment.unwrap();
    assert_eq!(task.defect_id, defect_id);
    assert_eq!(task.target_branch, "refs/heads/feature/agy");
    assert_eq!(task.required_order, VerificationOrder::RcExternalBrowserE2e);
    assert_eq!(*agy_acks.0.borrow(), vec![defect_id]);

    // Lease expiry allows reclaim with a fresh lease token; stale token is rejected.
    store.advance_ms(301_000);
    assert!(matches!(
        agy.settle_repair(
            defect_id,
            task.lease_token,
            "c".repeat(40),
            "3".repeat(40),
            None
        ),
        Err(DlqError::LeaseExpired(_))
    ));
    let reclaimed = agy
        .claim_next()
        .unwrap()
        .expect("expired lease reclaimable");
    assert_ne!(reclaimed.lease_token, task.lease_token);

    // Exhausting budget escalates to unclaimed_pool and emits forge.defects.rc.unclaimed.
    let receipt = agy
        .settle_budget_spent(
            defect_id,
            reclaimed.lease_token,
            Some("4".repeat(40)),
            "repair budget exhausted after rc-smoke failures",
        )
        .unwrap();
    assert_eq!(receipt.status, DefectStatus::UnclaimedPool);
    let escalated_notice = receipt.notification.expect("unclaimed notification");
    assert_eq!(escalated_notice.stream, "FORGE_DEFECTS");
    assert_eq!(escalated_notice.subject, "forge.defects.rc.unclaimed");

    // Grok consumes the unclaimed pool notification and receives a task on feature/grok.
    let DefectConsumeOutcome::Claimed {
        task: pool_task,
        acknowledgment: pool_ack,
    } = grok
        .consume(&escalated_notice.subject, &escalated_notice.payload)
        .unwrap()
    else {
        panic!("expected pool claim");
    };
    pool_ack.unwrap();
    assert_eq!(pool_task.defect_id, defect_id);
    assert_eq!(pool_task.target_branch, "refs/heads/feature/grok");
    assert_eq!(pool_task.author_agent, "agy");
    assert_eq!(pool_task.assigned_agent, "grok");

    // Recording the repair commit transitions to verifying_high_order.
    let repair_receipt = grok
        .settle_repair(
            defect_id,
            pool_task.lease_token,
            "d".repeat(40),
            "5".repeat(40),
            Some("fixed rc-smoke regression".into()),
        )
        .unwrap();
    assert_eq!(repair_receipt.status, DefectStatus::VerifyingHighOrder);
    assert_eq!(
        repair_receipt.repair_commit_oid.as_deref(),
        Some("d".repeat(40).as_str())
    );
}

#[test]
fn landed_pr_failure_verifies_the_merge_sha_and_restores_main_before_settlement() {
    use crate::event_delivery::{StageOneArtifactRef, WorkspacePrReady, WorkspacePvcReady};
    use std::cell::RefCell;

    let rev = |oid: &str, tree: &str| Revision {
        oid: oid.repeat(40),
        tree: tree.repeat(40),
    };
    let healthy = rev("a", "1");
    let landed = rev("b", "2");
    let restored = rev("c", "1");
    let ready = WorkspacePrReady {
        workspace: WorkspacePvcReady {
            owner: "mission-control".into(),
            project: "homelab".into(),
            agent: "codex".into(),
            namespace: "cicd".into(),
            claim: "forge-codex-proxy-smoke-workspace".into(),
            lease: uuid::Uuid::new_v4(),
            branch: "feature/codex".into(),
            head_sha: "d".repeat(40),
        },
        work_item_id: uuid::Uuid::new_v4(),
        pr_number: 12,
        candidate_tree_sha: "3".repeat(40),
        unit_test_run: StageOneArtifactRef {
            locator: "unit".into(),
            sha256: "e".repeat(64),
        },
        component_test_report: StageOneArtifactRef {
            locator: "component".into(),
            sha256: "f".repeat(64),
        },
    };
    let turn = Turn {
        id: uuid::Uuid::new_v4(),
        healthy: healthy.clone(),
        author: "codex".into(),
        source_branch: Some("refs/heads/feature/codex".into()),
        defect_anchor: None,
        qualified: None,
        open_defect: None,
    };
    let effects = RefCell::new(vec![]);
    let suites = Double::new(|verified: Verify| {
        assert_eq!(verified.order, VerificationOrder::MainEmbeddedE2e);
        assert_eq!(verified.candidate, landed);
        effects.borrow_mut().push("verify");
        Ok(Receipt {
            verified,
            outcome: Err(GateFailure {
                repro_target: "embedded-saga".into(),
                summary: "the exact merged tree failed verification".into(),
                artifact_sha256: "0".repeat(64),
            }),
        })
    });
    let git = Double::new(|request| match request {
        GitRequest::TreeExactRevertCommit { head, healthy_tree } => {
            assert_eq!(head, landed);
            assert_eq!(healthy_tree, healthy.tree);
            effects.borrow_mut().push("restore");
            Ok(GitResponse::Observed(restored.clone()))
        }
        GitRequest::Promote {
            expected,
            candidate,
        } => {
            assert_eq!(expected, landed);
            assert_eq!(candidate, restored);
            effects.borrow_mut().push("cas");
            Ok(GitResponse::Observed(candidate))
        }
        _ => panic!("unexpected mutation while handling the failed merge"),
    });
    let store = Double::new(|request| {
        let StoreRequest::Settle {
            decision: Decision::Quarantined {
                restored: observed, ..
            },
            notifications,
            ..
        } = request
        else {
            panic!("expected quarantined settlement");
        };
        assert_eq!(observed, restored);
        assert_eq!(notifications[0].stream, "FORGE_DEFECTS");
        effects.borrow_mut().push("settle");
        Ok(StoreResponse::Settled)
    });
    BranchGuardian::new(
        "forge/homelab",
        "homelab",
        BranchGuardianConfig::Main,
        &git,
        &suites,
        &store,
    )
    .verify_landed_main(
        &ready,
        &feature_merge::MergedMain {
            previous_oid: healthy.oid.clone(),
            revision: landed.clone(),
        },
        |source| {
            assert_eq!(source.before_oid, healthy.oid);
            assert_eq!(source.after_oid, landed.oid);
            Ok(turn)
        },
    )
    .unwrap();
    assert_eq!(*effects.borrow(), ["verify", "restore", "cas", "settle"]);
}
