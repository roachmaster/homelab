//! Unit tests for `GitHubRefPort`, `LocalGitMergeTree`, `GuardianSuiteRunner`,
//! and `rc_smoke_bridge`.

use super::git_ref::{
    GitHubRefApiRequest, GitHubRefApiResponse, GitHubRefPort, MergeTreeRevertRequest,
    MergeTreeRevertResponse,
};
use super::routes::GUARDIAN_PRINCIPAL;
use super::suite_runner::{
    rc_smoke_bridge, GuardianSuiteRunner, Order2VerifyRequest, RcSmokeContext, RcSmokeDestination,
    RcSmokeDispatchConfig, RcSmokeJobOrder, SuiteOutcome,
};
use super::*;
use forge_core::ingress::{Envelope, Header};
use forge_core::io_client::IoClient;
use std::collections::VecDeque;
use std::sync::Mutex;

fn sha40(ch: char) -> String {
    std::iter::repeat_n(ch, 40).collect()
}

fn sha64(ch: char) -> String {
    std::iter::repeat_n(ch, 64).collect()
}

struct ScriptedApi {
    replies: Mutex<VecDeque<Result<GitHubRefApiResponse, String>>>,
    calls: Mutex<Vec<GitHubRefApiRequest>>,
}

impl ScriptedApi {
    fn new(replies: Vec<Result<GitHubRefApiResponse, String>>) -> Self {
        Self {
            replies: Mutex::new(VecDeque::from(replies)),
            calls: Mutex::new(Vec::new()),
        }
    }
}

impl IoClient for ScriptedApi {
    type Request = GitHubRefApiRequest;
    type Response = GitHubRefApiResponse;
    type Error = String;

    fn execute(&self, request: GitHubRefApiRequest) -> Result<GitHubRefApiResponse, String> {
        self.calls.lock().unwrap().push(request);
        self.replies
            .lock()
            .unwrap()
            .pop_front()
            .expect("unexpected GitHubRefApiRequest")
    }
}

struct ScriptedMergeTree(Mutex<VecDeque<Result<MergeTreeRevertResponse, GuardianError>>>);

impl IoClient for ScriptedMergeTree {
    type Request = MergeTreeRevertRequest;
    type Response = MergeTreeRevertResponse;
    type Error = GuardianError;

    fn execute(
        &self,
        _request: MergeTreeRevertRequest,
    ) -> Result<MergeTreeRevertResponse, GuardianError> {
        self.0
            .lock()
            .unwrap()
            .pop_front()
            .expect("unexpected MergeTreeRevertRequest")
    }
}

#[test]
fn github_ref_port_handles_inspect_promote_cas_reset_revert_commit_and_merge_tree() {
    let healthy = Revision {
        oid: sha40('a'),
        tree: sha40('1'),
    };
    let candidate = Revision {
        oid: sha40('b'),
        tree: sha40('2'),
    };
    let reverted = Revision {
        oid: sha40('c'),
        tree: sha40('1'),
    };
    let event = BranchPublished {
        repository: "roachmaster/homelab".into(),
        ref_name: "refs/heads/feature/agy".into(),
        before_oid: healthy.oid.clone(),
        after_oid: candidate.oid.clone(),
    };

    // 1. Main InspectRef + TreeExactRevertCommit + MergeTreeRevert (clean & conflict) + Promote
    let api = ScriptedApi::new(vec![
        // InspectRef: GetRef(main), GetCommit(healthy), GetCommit(candidate)
        Ok(GitHubRefApiResponse::Ref(Some(healthy.oid.clone()))),
        Ok(GitHubRefApiResponse::Commit {
            oid: healthy.oid.clone(),
            tree: healthy.tree.clone(),
            parents: vec![],
        }),
        Ok(GitHubRefApiResponse::Commit {
            oid: candidate.oid.clone(),
            tree: candidate.tree.clone(),
            parents: vec![healthy.oid.clone()],
        }),
        // TreeExactRevertCommit
        Ok(GitHubRefApiResponse::Commit {
            oid: reverted.oid.clone(),
            tree: healthy.tree.clone(),
            parents: vec![candidate.oid.clone()],
        }),
        // MergeTreeRevert: GetCommit(culprit)
        Ok(GitHubRefApiResponse::Commit {
            oid: candidate.oid.clone(),
            tree: candidate.tree.clone(),
            parents: vec![healthy.oid.clone()],
        }),
        // Promote: GetRepository, GetRef(main), CompareAndSwapRef(force=false), GetCommit(candidate)
        Ok(GitHubRefApiResponse::Repository {
            full_name: "roachmaster/homelab".into(),
            node_id: "R_kgDO123".into(),
        }),
        Ok(GitHubRefApiResponse::Ref(Some(healthy.oid.clone()))),
        Ok(GitHubRefApiResponse::CasUpdated {
            client_mutation_id: candidate.oid.clone(),
        }),
        Ok(GitHubRefApiResponse::Commit {
            oid: candidate.oid.clone(),
            tree: candidate.tree.clone(),
            parents: vec![healthy.oid.clone()],
        }),
    ]);
    let merge_tree = ScriptedMergeTree(Mutex::new(VecDeque::from([Ok(MergeTreeRevertResponse {
        tree: Some(sha40('9')),
    })])));
    let port = GitHubRefPort::with_merge_tree(
        "roachmaster/homelab",
        BranchGuardianConfig::Main,
        api,
        merge_tree,
    )
    .unwrap();

    let GitResponse::Staged(staged) = port
        .execute(GitRequest::InspectRef {
            config: BranchGuardianConfig::Main,
            event,
            healthy: healthy.clone(),
        })
        .unwrap()
    else {
        panic!("expected Staged");
    };
    assert_eq!(staged.head, healthy);
    assert_eq!(staged.candidate, candidate);

    assert_eq!(
        port.execute(GitRequest::TreeExactRevertCommit {
            head: candidate.clone(),
            healthy_tree: healthy.tree.clone(),
        })
        .unwrap(),
        GitResponse::Observed(reverted)
    );
    assert_eq!(
        port.execute(GitRequest::MergeTreeRevert {
            head: candidate.clone(),
            culprit_oid: candidate.oid.clone(),
        })
        .unwrap(),
        GitResponse::MergeTree {
            tree: Some(sha40('9'))
        }
    );
    assert_eq!(
        port.execute(GitRequest::Promote {
            expected: healthy.clone(),
            candidate: candidate.clone(),
        })
        .unwrap(),
        GitResponse::Observed(candidate.clone())
    );

    // CompareAndSwapReset is rejected on Main (only allowed on Rc).
    assert_eq!(
        port.execute(GitRequest::CompareAndSwapReset {
            expected: candidate.clone(),
            healthy: healthy.clone(),
        })
        .unwrap_err(),
        GuardianError::Unsupported
    );

    // 2. Rc CompareAndSwapReset uses force=true CAS with exact before_oid.
    let rc_api = ScriptedApi::new(vec![
        Ok(GitHubRefApiResponse::Repository {
            full_name: "roachmaster/homelab".into(),
            node_id: "R_kgDO123".into(),
        }),
        Ok(GitHubRefApiResponse::CasUpdated {
            client_mutation_id: healthy.oid.clone(),
        }),
        Ok(GitHubRefApiResponse::Commit {
            oid: healthy.oid.clone(),
            tree: healthy.tree.clone(),
            parents: vec![],
        }),
    ]);
    let rc_port =
        GitHubRefPort::new("roachmaster/homelab", BranchGuardianConfig::Rc, rc_api).unwrap();
    assert_eq!(
        rc_port
            .execute(GitRequest::CompareAndSwapReset {
                expected: candidate.clone(),
                healthy: healthy.clone(),
            })
            .unwrap(),
        GitResponse::Observed(healthy.clone())
    );

    // 3. Release initial bootstrap creates refs/heads/release when absent (404 -> None).
    let rel_api = ScriptedApi::new(vec![
        Ok(GitHubRefApiResponse::Ref(None)),
        Ok(GitHubRefApiResponse::Commit {
            oid: candidate.oid.clone(),
            tree: candidate.tree.clone(),
            parents: vec![],
        }),
        Ok(GitHubRefApiResponse::Repository {
            full_name: "roachmaster/homelab".into(),
            node_id: "R_kgDO123".into(),
        }),
        Ok(GitHubRefApiResponse::Ref(None)),
        Ok(GitHubRefApiResponse::RefCreated {
            ref_name: "refs/heads/release".into(),
            oid: candidate.oid.clone(),
        }),
        Ok(GitHubRefApiResponse::Commit {
            oid: candidate.oid.clone(),
            tree: candidate.tree.clone(),
            parents: vec![],
        }),
    ]);
    let rel_port = GitHubRefPort::new(
        "roachmaster/homelab",
        BranchGuardianConfig::Release,
        rel_api,
    )
    .unwrap();
    let rel_event = BranchPublished {
        repository: "roachmaster/homelab".into(),
        ref_name: "refs/heads/rc".into(),
        before_oid: healthy.oid.clone(),
        after_oid: candidate.oid.clone(),
    };
    let GitResponse::Staged(rel_staged) = rel_port
        .execute(GitRequest::InspectRef {
            config: BranchGuardianConfig::Release,
            event: rel_event,
            healthy: healthy.clone(),
        })
        .unwrap()
    else {
        panic!("expected Staged");
    };
    assert_eq!(rel_staged.head, healthy);
    assert_eq!(
        rel_port
            .execute(GitRequest::Promote {
                expected: healthy,
                candidate: candidate.clone(),
            })
            .unwrap(),
        GitResponse::Observed(candidate)
    );
}

#[test]
fn guardian_suite_runner_routes_order3_for_both_rc_and_main_precheck_with_40_hex_commit() {
    struct SpyO2(Mutex<Vec<Order2VerifyRequest>>);
    impl IoClient for SpyO2 {
        type Request = Order2VerifyRequest;
        type Response = SuiteOutcome;
        type Error = GuardianError;
        fn execute(&self, req: Order2VerifyRequest) -> Result<SuiteOutcome, GuardianError> {
            self.0.lock().unwrap().push(req);
            Ok(SuiteOutcome::Pass)
        }
    }
    struct SpyO3 {
        orders: Mutex<Vec<RcSmokeJobOrder>>,
        fail: bool,
    }
    impl IoClient for SpyO3 {
        type Request = RcSmokeJobOrder;
        type Response = SuiteOutcome;
        type Error = GuardianError;
        fn execute(&self, req: RcSmokeJobOrder) -> Result<SuiteOutcome, GuardianError> {
            req.validate()?;
            self.orders.lock().unwrap().push(req);
            if self.fail {
                Ok(SuiteOutcome::Fail {
                    repro_target: "rc-smoke".into(),
                    summary: "order-3 browser e2e failed".into(),
                    artifact_sha256: sha64('f'),
                })
            } else {
                Ok(SuiteOutcome::Pass)
            }
        }
    }

    let cand = Revision {
        oid: sha40('e'),
        tree: sha40('7'),
    };

    // Rc tier -> Order 3 reaches forge-rc-smoke with full 40-hex source_commit.
    let rc_runner = GuardianSuiteRunner::new(
        RcSmokeDispatchConfig::for_rc(
            "/var/lib/forge/rc-checkout",
            "rc-smoke-mission-control",
            None,
        ),
        SpyO2(Mutex::new(Vec::new())),
        SpyO3 {
            orders: Mutex::new(Vec::new()),
            fail: false,
        },
    );
    let receipt = rc_runner
        .execute(Verify {
            candidate: cand.clone(),
            order: VerificationOrder::RcExternalBrowserE2e,
        })
        .unwrap();
    assert!(receipt.outcome.is_ok());

    // Main tier QuarantinePrecheck -> Order 3 ALSO reaches forge-rc-smoke, and Order 2 reaches O2.
    let main_o3 = SpyO3 {
        orders: Mutex::new(Vec::new()),
        fail: true,
    };
    let main_runner = GuardianSuiteRunner::new(
        RcSmokeDispatchConfig::for_main_precheck(
            "/var/lib/forge/precheck-checkout",
            "rc-smoke-mission-control",
            Some("/opt/forge/bin/rc-smoke".into()),
        ),
        SpyO2(Mutex::new(Vec::new())),
        main_o3,
    );
    let precheck_receipt = main_runner
        .execute(Verify {
            candidate: cand.clone(),
            order: VerificationOrder::RcExternalBrowserE2e,
        })
        .unwrap();
    assert!(precheck_receipt.outcome.is_err());

    let o2_receipt = main_runner
        .execute(Verify {
            candidate: cand.clone(),
            order: VerificationOrder::MainEmbeddedE2e,
        })
        .unwrap();
    assert!(o2_receipt.outcome.is_ok());

    // ProvenanceReceipt (Release) never runs a suite.
    assert_eq!(
        main_runner
            .execute(Verify {
                candidate: cand.clone(),
                order: VerificationOrder::ProvenanceReceipt,
            })
            .unwrap_err(),
        GuardianError::Unsupported
    );

    // Frozen rc_smoke_bridge enforces GUARDIAN_PRINCIPAL and 40-hex source_commit.
    let port = SpyO3 {
        orders: Mutex::new(Vec::new()),
        fail: false,
    };
    let bridge = rc_smoke_bridge().unwrap();
    let order =
        RcSmokeDispatchConfig::for_rc("/var/lib/forge/rc", "rc-smoke-mission-control", None)
            .build_order(&cand)
            .unwrap();
    assert_eq!(order.source_commit.len(), 40);
    assert!(order.release_name.starts_with("forge-rc-smoke-rc-"));

    let denied = bridge.dispatch(
        Envelope::new(
            Header::new(RcSmokeDestination::Run.route(), "corr-deny").unwrap(),
            order.clone(),
        ),
        &RcSmokeContext {
            principal: "forge_coding_worker",
            runner: &port,
        },
    );
    assert!(denied.is_err());
    assert!(port.orders.lock().unwrap().is_empty());

    let ok = bridge
        .dispatch(
            Envelope::new(
                Header::new(RcSmokeDestination::Run.route(), "corr-ok").unwrap(),
                order,
            ),
            &RcSmokeContext {
                principal: GUARDIAN_PRINCIPAL,
                runner: &port,
            },
        )
        .unwrap();
    assert_eq!(ok.payload, SuiteOutcome::Pass);
    assert_eq!(port.orders.lock().unwrap().len(), 1);
}
