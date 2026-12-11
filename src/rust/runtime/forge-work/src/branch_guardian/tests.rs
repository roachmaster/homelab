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
