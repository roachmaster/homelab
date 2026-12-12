use super::*;
use forge_core::io_client::IoClient;
use std::cell::RefCell;

pub(super) struct Double<Q, R, F>(F, std::marker::PhantomData<fn(Q) -> R>);

impl<Q, R, F: Fn(Q) -> Result<R, GuardianError>> Double<Q, R, F> {
    pub(super) fn new(effect: F) -> Self {
        Self(effect, std::marker::PhantomData)
    }
}

impl<Q, R, F: Fn(Q) -> Result<R, GuardianError>> IoClient for Double<Q, R, F> {
    type Request = Q;
    type Response = R;
    type Error = GuardianError;

    fn execute(&self, request: Q) -> Result<R, GuardianError> {
        (self.0)(request)
    }
}

fn revision(oid: char, tree: char) -> Revision {
    Revision {
        oid: oid.to_string().repeat(40),
        tree: tree.to_string().repeat(40),
    }
}

pub(super) fn evaluate_publication(pass: bool) -> Decision {
    let event = BranchPublished {
        repository: "forge/homelab".into(),
        ref_name: "refs/heads/feature/codex".into(),
        before_oid: "a".repeat(40),
        after_oid: "b".repeat(40),
    };
    let healthy = revision('a', '1');
    let candidate = revision('c', '2');
    let remote = RefCell::new(if pass {
        healthy.clone()
    } else {
        candidate.clone()
    });
    let effects = RefCell::new(Vec::new());
    let turn = Turn {
        id: uuid::Uuid::from_u128(1),
        healthy: healthy.clone(),
        author: "codex".to_owned(),
        source_branch: Some("refs/heads/feature/codex".to_owned()),
        defect_anchor: None,
        qualified: None,
        open_defect: None,
    };
    let failure = GateFailure {
        repro_target: "embedded-saga".into(),
        summary: "embedded saga rejected candidate".into(),
        artifact_sha256: "f".repeat(64),
    };
    let store = Double::new(|request| match request {
        StoreRequest::Claim {
            config,
            event: published,
        } => {
            assert_eq!(config, BranchGuardianConfig::Main);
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
            assert_eq!(notifications.len(), 1);
            let notification = &notifications[0];
            if pass {
                assert_eq!(decision, Decision::Promoted(candidate.clone()));
                assert_eq!(notification.stream, "FORGE_WORKSPACES");
                assert_eq!(notification.subject, "forge.workspaces.wake");
                let payload: serde_json::Value =
                    serde_json::from_slice(&notification.payload).unwrap();
                assert_eq!(payload["kind"], "workspace_wake");
                assert_eq!(payload["project"], "homelab");
            } else {
                assert_eq!(
                    decision,
                    Decision::Quarantined {
                        restored: remote.borrow().clone(),
                        failure: failure.clone(),
                    }
                );
                assert_eq!(notification.stream, "FORGE_DEFECTS");
                assert_eq!(notification.subject, "forge.defects.main.codex");
                let payload: serde_json::Value =
                    serde_json::from_slice(&notification.payload).unwrap();
                assert_eq!(payload["culprit_oid"], event.after_oid);
                assert_eq!(payload["healthy_anchor_oid"], healthy.oid);
                assert_eq!(payload["failure_artifact_sha256"], failure.artifact_sha256);
            }
            effects.borrow_mut().push("settle");
            Ok(StoreResponse::Settled)
        }
    });
    let git = Double::new(|request| match request {
        GitRequest::FetchAndStage {
            event: published,
            healthy: anchor,
            ..
        } => {
            assert_eq!(published, event);
            assert_eq!(anchor, healthy);
            effects.borrow_mut().push("stage");
            Ok(GitResponse::Staged(Staged {
                source_oid: published.after_oid,
                head: remote.borrow().clone(),
                candidate: candidate.clone(),
            }))
        }
        GitRequest::Promote {
            expected,
            candidate: tested,
        } => {
            assert_eq!(expected, *remote.borrow());
            assert_eq!(tested, candidate);
            remote.replace(tested.clone());
            effects.borrow_mut().push("merge");
            Ok(GitResponse::Observed(tested))
        }
        GitRequest::TreeExactRevertCommit { head, healthy_tree } => {
            assert_eq!(head, *remote.borrow());
            assert_ne!(head.tree, healthy.tree);
            assert_eq!(healthy_tree, healthy.tree);
            let commit = Revision {
                oid: "d".repeat(40),
                tree: healthy_tree,
            };
            remote.replace(commit.clone());
            effects.borrow_mut().push("commit-tree");
            Ok(GitResponse::Observed(commit))
        }
        other => panic!("unexpected git request: {other:?}"),
    });
    let suite = Double::new(|verified: Verify| {
        assert_eq!(verified.candidate, candidate);
        assert_eq!(verified.order, VerificationOrder::MainEmbeddedE2e);
        effects.borrow_mut().push("verify");
        let outcome = if pass { Ok(()) } else { Err(failure.clone()) };
        Ok(Receipt { verified, outcome })
    });
    let guardian = BranchGuardian::new(
        "forge/homelab",
        "homelab",
        BranchGuardianConfig::Main,
        &git,
        &suite,
        &store,
    );
    let decision = guardian.evaluate(event.clone()).unwrap();
    if pass {
        assert!(matches!(decision, Decision::Promoted(_)));
        assert_eq!(*remote.borrow(), candidate);
        assert_eq!(
            *effects.borrow(),
            ["claim", "stage", "verify", "merge", "settle"]
        );
    } else {
        assert!(matches!(decision, Decision::Quarantined { .. }));
        assert_eq!(remote.borrow().tree, healthy.tree);
        assert_eq!(
            *effects.borrow(),
            ["claim", "stage", "verify", "commit-tree", "settle"]
        );
    }
    decision
}
