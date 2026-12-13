use super::turn_fixture::Double;
use super::*;
use std::cell::RefCell;

fn revision(oid: char, tree: char) -> Revision {
    Revision {
        oid: oid.to_string().repeat(40),
        tree: tree.to_string().repeat(40),
    }
}

fn failure() -> GateFailure {
    GateFailure {
        repro_target: "rc-smoke".into(),
        summary: "external browser e2e rejected candidate".into(),
        artifact_sha256: "f".repeat(64),
    }
}

/// The rc guardian evaluates a main promotion: Order-3 verification, then
/// either a CAS advance of refs/heads/rc or a CAS reset to H_rc with the
/// dual defect + excise outbox.
pub(super) fn evaluate_rc(pass: bool) -> Decision {
    let event = BranchPublished {
        repository: "forge/homelab".into(),
        ref_name: "refs/heads/main".into(),
        before_oid: "a".repeat(40),
        after_oid: "b".repeat(40),
    };
    let healthy = revision('a', '1');
    let candidate = revision('c', '2');
    let turn = Turn {
        id: uuid::Uuid::from_u128(2),
        healthy: healthy.clone(),
        author: "codex".to_owned(),
        source_branch: Some("refs/heads/feature/codex".to_owned()),
        defect_anchor: None,
        qualified: None,
        open_defect: None,
    };
    let effects = RefCell::new(Vec::new());
    let store = Double::new(|request| match request {
        StoreRequest::Claim {
            config,
            event: published,
        } => {
            assert_eq!(config, BranchGuardianConfig::Rc);
            assert_eq!(published, event);
            effects.borrow_mut().push("claim");
            Ok(StoreResponse::Claimed(turn.clone()))
        }
        StoreRequest::Settle {
            turn: claimed,
            event: published,
            decision,
            notifications,
        } => {
            assert_eq!(claimed, turn);
            assert_eq!(published, event);
            if pass {
                assert_eq!(decision, Decision::Promoted(candidate.clone()));
                assert_eq!(notifications.len(), 1);
                assert_eq!(notifications[0].stream, "FORGE_GUARDIANS");
                assert_eq!(notifications[0].subject, "forge.guardian.rc.promoted");
                let payload: serde_json::Value =
                    serde_json::from_slice(&notifications[0].payload).unwrap();
                assert_eq!(payload["candidate_oid"], candidate.oid);
                assert_eq!(payload["candidate_tree_sha"], candidate.tree);
            } else {
                assert_eq!(
                    decision,
                    Decision::Quarantined {
                        restored: healthy.clone(),
                        failure: failure()
                    }
                );
                assert_eq!(notifications.len(), 2);
                assert_eq!(notifications[0].stream, "FORGE_DEFECTS");
                assert_eq!(notifications[0].subject, "forge.defects.rc.codex");
                let defect: serde_json::Value =
                    serde_json::from_slice(&notifications[0].payload).unwrap();
                assert_eq!(defect["source_branch"], "refs/heads/feature/codex");
                assert_eq!(defect["culprit_oid"], event.after_oid);
                assert_eq!(defect["healthy_anchor_oid"], healthy.oid);
                assert!(defect["defect_id"].as_str().is_some());
                assert_eq!(notifications[1].stream, "FORGE_GUARDIANS");
                assert_eq!(notifications[1].subject, "forge.guardian.main.excise");
                let payload: serde_json::Value =
                    serde_json::from_slice(&notifications[1].payload).unwrap();
                assert_eq!(payload["culprit_oid"], event.after_oid);
                assert_eq!(payload["rc_healthy_oid"], healthy.oid);
                assert_eq!(payload["rc_healthy_tree_sha"], healthy.tree);
                assert_eq!(payload["author_agent"], "codex");
            }
            effects.borrow_mut().push("settle");
            Ok(StoreResponse::Settled)
        }
    });
    let git = Double::new(|request| match request {
        GitRequest::FetchAndStage {
            config,
            event: published,
            healthy: anchor,
        } => {
            assert_eq!(config, BranchGuardianConfig::Rc);
            assert_eq!(published, event);
            assert_eq!(anchor, healthy);
            effects.borrow_mut().push("stage");
            Ok(GitResponse::Staged(Staged {
                source_oid: published.after_oid,
                head: candidate.clone(),
                candidate: candidate.clone(),
            }))
        }
        GitRequest::Promote {
            expected,
            candidate: tested,
        } => {
            assert_eq!(expected, candidate);
            assert_eq!(tested, candidate);
            effects.borrow_mut().push("promote");
            Ok(GitResponse::Observed(tested))
        }
        GitRequest::CompareAndSwapReset {
            expected,
            healthy: anchor,
        } => {
            assert_eq!(expected, candidate);
            assert_eq!(anchor, healthy);
            effects.borrow_mut().push("cas-reset");
            Ok(GitResponse::Observed(anchor))
        }
        other => panic!("unexpected git request: {other:?}"),
    });
    let suite = Double::new(|verified: Verify| {
        assert_eq!(verified.candidate, candidate);
        assert_eq!(verified.order, VerificationOrder::RcExternalBrowserE2e);
        effects.borrow_mut().push("verify");
        let outcome = if pass { Ok(()) } else { Err(failure()) };
        Ok(Receipt { verified, outcome })
    });
    let guardian = BranchGuardian::new(
        "forge/homelab",
        "homelab",
        BranchGuardianConfig::Rc,
        &git,
        &suite,
        &store,
    );
    let decision = guardian.evaluate(event.clone()).unwrap();
    if pass {
        assert_eq!(
            *effects.borrow(),
            ["claim", "stage", "verify", "promote", "settle"]
        );
    } else {
        assert_eq!(
            *effects.borrow(),
            ["claim", "stage", "verify", "cas-reset", "settle"]
        );
    }
    decision
}

/// The main guardian consumes an excise notice whose culprit is still the
/// main tip: it restores the rc-healthy tree as a new commit atop the culprit
/// and fast-forwards main to it.
pub(super) fn evaluate_excise_tip() -> Decision {
    let healthy = revision('a', '1');
    let culprit = revision('b', '2');
    let restored = revision('d', '1');
    let excise = ExciseNotice {
        defect_id: uuid::Uuid::from_u128(9),
        culprit_oid: culprit.oid.clone(),
        rc_healthy_oid: healthy.oid.clone(),
        rc_healthy_tree_sha: healthy.tree.clone(),
        author_agent: "codex".to_owned(),
    };
    let claim_event = BranchPublished {
        repository: "forge/homelab".into(),
        ref_name: "refs/heads/main".into(),
        before_oid: healthy.oid.clone(),
        after_oid: culprit.oid.clone(),
    };
    let turn = Turn {
        id: uuid::Uuid::from_u128(3),
        healthy: healthy.clone(),
        author: "codex".to_owned(),
        source_branch: None,
        defect_anchor: Some(healthy.clone()),
        qualified: None,
        open_defect: None,
    };
    let effects = RefCell::new(Vec::new());
    let store = Double::new(|request| match request {
        StoreRequest::Claim {
            config,
            event: published,
        } => {
            assert_eq!(config, BranchGuardianConfig::Main);
            assert_eq!(published, claim_event);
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
                Decision::Excised {
                    restored: restored.clone()
                }
            );
            assert_eq!(notifications.len(), 1);
            assert_eq!(notifications[0].stream, "FORGE_WORKSPACES");
            assert_eq!(notifications[0].subject, "forge.workspaces.wake");
            effects.borrow_mut().push("settle");
            Ok(StoreResponse::Settled)
        }
    });
    let git = Double::new(|request| match request {
        GitRequest::FetchAndStage {
            event: published, ..
        } => {
            assert_eq!(published.after_oid, culprit.oid);
            effects.borrow_mut().push("stage");
            Ok(GitResponse::Staged(Staged {
                source_oid: culprit.oid.clone(),
                head: culprit.clone(),
                candidate: culprit.clone(),
            }))
        }
        GitRequest::TreeExactRevertCommit { head, healthy_tree } => {
            assert_eq!(head, culprit);
            assert_eq!(healthy_tree, healthy.tree);
            effects.borrow_mut().push("commit-tree");
            Ok(GitResponse::Observed(restored.clone()))
        }
        GitRequest::Promote {
            expected,
            candidate,
        } => {
            assert_eq!(expected, culprit);
            assert_eq!(candidate, restored);
            effects.borrow_mut().push("promote");
            Ok(GitResponse::Observed(candidate))
        }
        other => panic!("unexpected git request: {other:?}"),
    });
    let suite = Double::new(|_: Verify| -> Result<Receipt, GuardianError> {
        panic!("the tip excise case runs no suite")
    });
    let guardian = BranchGuardian::new(
        "forge/homelab",
        "homelab",
        BranchGuardianConfig::Main,
        &git,
        &suite,
        &store,
    );
    let decision = guardian.evaluate_excise(excise).unwrap();
    assert_eq!(
        *effects.borrow(),
        ["claim", "stage", "commit-tree", "promote", "settle"]
    );
    decision
}

/// The release promoter advances refs/heads/release only behind a qualifying
/// H_rc receipt for exactly the staged candidate.
pub(super) fn evaluate_release(qualified: Option<QualifyingReceipt>) -> Decision {
    let event = BranchPublished {
        repository: "forge/homelab".into(),
        ref_name: "refs/heads/rc".into(),
        before_oid: "a".repeat(40),
        after_oid: "c".repeat(40),
    };
    let anchor = revision('e', '5');
    let candidate = revision('c', '2');
    let expect_promotion = qualified.as_ref().map(|receipt| &receipt.candidate) == Some(&candidate);
    let turn = Turn {
        id: uuid::Uuid::from_u128(4),
        healthy: anchor.clone(),
        author: "unclaimed".to_owned(),
        source_branch: None,
        defect_anchor: None,
        qualified: qualified.clone(),
        open_defect: None,
    };
    let effects = RefCell::new(Vec::new());
    let store = Double::new(|request| match request {
        StoreRequest::Claim {
            config,
            event: published,
        } => {
            assert_eq!(config, BranchGuardianConfig::Release);
            assert_eq!(published, event);
            effects.borrow_mut().push("claim");
            Ok(StoreResponse::Claimed(turn.clone()))
        }
        StoreRequest::Settle {
            decision,
            notifications,
            ..
        } => {
            if expect_promotion {
                assert_eq!(decision, Decision::Promoted(candidate.clone()));
                assert_eq!(notifications.len(), 1);
                assert_eq!(notifications[0].stream, "FORGE_GUARDIANS");
                assert_eq!(notifications[0].subject, "forge.guardian.release.build");
                let payload: serde_json::Value =
                    serde_json::from_slice(&notifications[0].payload).unwrap();
                assert_eq!(payload["schema_version"], 1);
                let event_id: uuid::Uuid =
                    serde_json::from_value(payload["event_id"].clone()).unwrap();
                assert!(!event_id.is_nil());
                assert_eq!(payload["kind"], "release.build.requested");
                assert_eq!(payload["candidate_oid"], candidate.oid);
                assert_eq!(
                    payload["receipt_turn_id"],
                    uuid::Uuid::from_u128(7).to_string()
                );
            } else {
                let reason = if qualified.is_none() {
                    RefusalReason::NoQualifyingReceipt
                } else {
                    RefusalReason::ReceiptMismatch
                };
                assert_eq!(decision, Decision::Refused { reason });
                assert!(notifications.is_empty());
            }
            effects.borrow_mut().push("settle");
            Ok(StoreResponse::Settled)
        }
    });
    let git = Double::new(|request| match request {
        GitRequest::InspectRef { config, .. } => {
            assert_eq!(config, BranchGuardianConfig::Release);
            effects.borrow_mut().push("inspect");
            Ok(GitResponse::Staged(Staged {
                source_oid: "c".repeat(40),
                head: anchor.clone(),
                candidate: candidate.clone(),
            }))
        }
        GitRequest::Promote {
            expected,
            candidate: tested,
        } => {
            assert!(expect_promotion, "a refused promotion must not reach git");
            assert_eq!(expected, anchor);
            assert_eq!(tested, candidate);
            effects.borrow_mut().push("promote");
            Ok(GitResponse::Observed(tested))
        }
        other => panic!("unexpected git request: {other:?}"),
    });
    let suite = Double::new(|_: Verify| -> Result<Receipt, GuardianError> {
        panic!("the release tier runs no suite")
    });
    let guardian = BranchGuardian::new(
        "forge/homelab",
        "homelab",
        BranchGuardianConfig::Release,
        &git,
        &suite,
        &store,
    );
    let decision = guardian.evaluate(event.clone()).unwrap();
    if expect_promotion {
        assert_eq!(*effects.borrow(), ["claim", "inspect", "promote", "settle"]);
    } else {
        assert_eq!(*effects.borrow(), ["claim", "inspect", "settle"]);
    }
    decision
}

/// An rc claim that cannot attribute the candidate to a feature branch
/// must fail before any git or suite effect: the ledger could not persist
/// the defect if verification failed.
pub(super) fn evaluate_rc_unattributed() -> Result<Decision, GuardianError> {
    let event = BranchPublished {
        repository: "forge/homelab".into(),
        ref_name: "refs/heads/main".into(),
        before_oid: "a".repeat(40),
        after_oid: "b".repeat(40),
    };
    let turn = Turn {
        id: uuid::Uuid::from_u128(5),
        healthy: revision('a', '1'),
        author: "codex".to_owned(),
        source_branch: None,
        defect_anchor: None,
        qualified: None,
        open_defect: None,
    };
    let store = Double::new(|request| match request {
        StoreRequest::Claim { .. } => Ok(StoreResponse::Claimed(turn.clone())),
        StoreRequest::Settle { .. } => panic!("an unattributed turn never settles"),
    });
    let git = Double::new(
        |request: GitRequest| -> Result<GitResponse, GuardianError> {
            panic!("an unattributed turn has no git effects: {request:?}")
        },
    );
    let suite = Double::new(|_: Verify| -> Result<Receipt, GuardianError> {
        panic!("an unattributed turn runs no suite")
    });
    let guardian = BranchGuardian::new(
        "forge/homelab",
        "homelab",
        BranchGuardianConfig::Rc,
        &git,
        &suite,
        &store,
    );
    guardian.evaluate(event)
}

/// An excise notice whose tree does not match the defect's recorded
/// healthy revision must fail before any git effect.
pub(super) fn evaluate_excise_anchor_mismatch() -> Result<Decision, GuardianError> {
    let healthy = revision('a', '1');
    let culprit = revision('b', '2');
    let excise = ExciseNotice {
        defect_id: uuid::Uuid::from_u128(9),
        culprit_oid: culprit.oid.clone(),
        rc_healthy_oid: healthy.oid.clone(),
        rc_healthy_tree_sha: healthy.tree.clone(),
        author_agent: "codex".to_owned(),
    };
    let turn = Turn {
        id: uuid::Uuid::from_u128(6),
        healthy: healthy.clone(),
        author: "codex".to_owned(),
        source_branch: None,
        defect_anchor: Some(revision('9', '9')),
        qualified: None,
        open_defect: None,
    };
    let store = Double::new(|request| match request {
        StoreRequest::Claim { .. } => Ok(StoreResponse::Claimed(turn.clone())),
        StoreRequest::Settle { .. } => panic!("a mismatched excise never settles"),
    });
    let git = Double::new(
        |request: GitRequest| -> Result<GitResponse, GuardianError> {
            panic!("a mismatched excise has no git effects: {request:?}")
        },
    );
    let suite = Double::new(|_: Verify| -> Result<Receipt, GuardianError> {
        panic!("a mismatched excise runs no suite")
    });
    let guardian = BranchGuardian::new(
        "forge/homelab",
        "homelab",
        BranchGuardianConfig::Main,
        &git,
        &suite,
        &store,
    );
    guardian.evaluate_excise(excise)
}
