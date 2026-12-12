//! Guardian BDD scenarios (Slices 4, 5, and Slice 6 `QuarantinePrecheck`) wired
//! against the real production `PgGuardianStore` (`GuardianStorePort`).
//!
//! When disposable PostgreSQL 16 is available (`pg16_available()`), every scenario
//! runs against a real socket-only PostgreSQL 16 instance migrated through `0087`
//! and enrolled via `sql/management/enroll-kernel-principals.sql`. In offline
//! branch pods without `initdb`, the same `PgGuardianStore` runs over the stateful
//! in-memory SQL `TransactionClient` in `backend.rs`.

#[path = "bdd_branch_guardian_pg/backend.rs"]
mod backend;

use backend::StatefulPgTx;
use forge_core::io_client::IoClient;
use forge_postgres::pg_fixture::{pg16_available, DisposablePostgresCluster};
use forge_postgres::{PgConfig, PgGuardianStore};
use forge_scene::bdd::{ensure, verify, Steps};
use forge_work::branch_guardian::{
    BranchGuardian, BranchGuardianConfig, BranchPublished, Decision, ExciseNotice, GateFailure,
    GitRequest, GitResponse, GuardianError, Receipt, Revision, Staged, VerificationOrder, Verify,
};
use std::marker::PhantomData;
use std::sync::{Arc, Mutex};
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

struct StoreHarness {
    _cluster: Option<DisposablePostgresCluster>,
    store: PgGuardianStore,
}

impl StoreHarness {
    fn new(base: &Revision) -> Self {
        let (cluster, store) = if pg16_available() {
            let cluster = DisposablePostgresCluster::start().unwrap();
            cluster
                .enroll_kernel_principals("mission-control", "homelab")
                .unwrap();
            let pg = PgConfig {
                host: cluster.root.display().to_string(),
                user: "forge_coding_reconciler".into(),
                ..PgConfig::new("mission-control")
            };
            (Some(cluster), PgGuardianStore::new(pg, "homelab"))
        } else {
            (
                None,
                PgGuardianStore::with_transactions(
                    "mission-control",
                    "homelab",
                    Arc::new(StatefulPgTx::default()),
                ),
            )
        };
        store
            .initialize_anchor(BranchGuardianConfig::Main, base)
            .unwrap();
        store
            .initialize_anchor(BranchGuardianConfig::Rc, base)
            .unwrap();
        store
            .initialize_anchor(BranchGuardianConfig::Release, base)
            .unwrap();
        Self {
            _cluster: cluster,
            store,
        }
    }
}

fn sha40(ch: char) -> String {
    std::iter::repeat_n(ch, 40).collect()
}

fn rev(oid: char, tree: char) -> Revision {
    Revision {
        oid: sha40(oid),
        tree: sha40(tree),
    }
}

#[derive(Default)]
struct PgGuardianWorld {
    decision: Option<Decision>,
}

#[test]
fn slice4_branch_guardian_feature_passes_against_pg_guardian_store() {
    let steps = Steps::<PgGuardianWorld>::new()
        .given(
            "the main guardian can verify a published feature candidate",
            |_, _| Ok(()),
        )
        .when("the candidate passes Order 2", |world, _| {
            let base = rev('1', 'a');
            let cand = rev('2', 'b');
            let harness = StoreHarness::new(&base);
            let git = FnPort::new(|req: GitRequest| match req {
                GitRequest::FetchAndStage { event, healthy, .. } => {
                    Ok(GitResponse::Staged(Staged {
                        source_oid: event.after_oid,
                        head: healthy,
                        candidate: cand.clone(),
                    }))
                }
                GitRequest::Promote { candidate, .. } => Ok(GitResponse::Observed(candidate)),
                _ => Err(GuardianError::Contract),
            });
            let suites = FnPort::new(|v: Verify| {
                Ok(Receipt {
                    verified: v,
                    outcome: Ok(()),
                })
            });
            let g = BranchGuardian::new(
                "roachmaster/homelab",
                "homelab",
                BranchGuardianConfig::Main,
                &git,
                &suites,
                &harness.store,
            );
            world.decision = Some(
                g.evaluate(BranchPublished {
                    repository: "roachmaster/homelab".into(),
                    ref_name: "refs/heads/feature/agy".into(),
                    before_oid: base.oid.clone(),
                    after_oid: cand.oid.clone(),
                })
                .map_err(|e| format!("{e:?}"))?,
            );
            Ok(())
        })
        .when("the candidate fails Order 2", |world, _| {
            let base = rev('1', 'a');
            let cand = rev('2', 'b');
            let reverted = rev('3', 'a');
            let harness = StoreHarness::new(&base);
            let art = harness
                .store
                .store_artifact("text/plain", b"order-2 failed")
                .map_err(|e| format!("{e:?}"))?;
            let git = FnPort::new(|req: GitRequest| match req {
                GitRequest::FetchAndStage { event, .. } => Ok(GitResponse::Staged(Staged {
                    source_oid: event.after_oid,
                    head: cand.clone(),
                    candidate: cand.clone(),
                })),
                GitRequest::TreeExactRevertCommit { .. } => {
                    Ok(GitResponse::Observed(reverted.clone()))
                }
                _ => Err(GuardianError::Contract),
            });
            let suites = FnPort::new(|v: Verify| {
                Ok(Receipt {
                    verified: v,
                    outcome: Err(GateFailure {
                        repro_target: "forge-work".into(),
                        summary: "order-2 failed".into(),
                        artifact_sha256: art.clone(),
                    }),
                })
            });
            let g = BranchGuardian::new(
                "roachmaster/homelab",
                "homelab",
                BranchGuardianConfig::Main,
                &git,
                &suites,
                &harness.store,
            );
            world.decision = Some(
                g.evaluate(BranchPublished {
                    repository: "roachmaster/homelab".into(),
                    ref_name: "refs/heads/feature/agy".into(),
                    before_oid: base.oid.clone(),
                    after_oid: cand.oid.clone(),
                })
                .map_err(|e| format!("{e:?}"))?,
            );
            Ok(())
        })
        .then(
            "the guardian promotes the verified revision and wakes workspaces",
            |world, _| {
                ensure(
                    matches!(world.decision, Some(Decision::Promoted(_))),
                    "expected promotion via PgGuardianStore",
                )
            },
        )
        .then(
            "the guardian restores the healthy tree and files a defect",
            |world, _| {
                ensure(
                    matches!(world.decision, Some(Decision::Quarantined { .. })),
                    "expected quarantine via PgGuardianStore",
                )
            },
        );
    let report = verify(include_str!("../features/branch_guardian.feature"), &steps).unwrap();
    assert_eq!(report.scenarios, 2);
}

fn seed_promoted_main(harness: &StoreHarness, base: &Revision, cand: &Revision) {
    let git = FnPort::new(|req: GitRequest| match req {
        GitRequest::FetchAndStage { event, healthy, .. } => Ok(GitResponse::Staged(Staged {
            source_oid: event.after_oid,
            head: healthy,
            candidate: cand.clone(),
        })),
        GitRequest::Promote { candidate, .. } => Ok(GitResponse::Observed(candidate)),
        _ => Err(GuardianError::Contract),
    });
    let suites = FnPort::new(|v: Verify| {
        Ok(Receipt {
            verified: v,
            outcome: Ok(()),
        })
    });
    let g = BranchGuardian::new(
        "roachmaster/homelab",
        "homelab",
        BranchGuardianConfig::Main,
        &git,
        &suites,
        &harness.store,
    );
    let res = g
        .evaluate(BranchPublished {
            repository: "roachmaster/homelab".into(),
            ref_name: "refs/heads/feature/codex".into(),
            before_oid: base.oid.clone(),
            after_oid: cand.oid.clone(),
        })
        .unwrap();
    assert_eq!(res, Decision::Promoted(cand.clone()));
}

#[test]
fn slice5_and_slice6_precheck_pass_against_pg_guardian_store() {
    let steps = Steps::<PgGuardianWorld>::new()
        .given(
            "the rc guardian can verify a promoted main candidate",
            |_, _| Ok(()),
        )
        .given(
            "the main guardian can excise a culprit commit named by an excise notice",
            |_, _| Ok(()),
        )
        .given(
            "the release promoter can verify a qualifying receipt for an rc candidate",
            |_, _| Ok(()),
        )
        .when("the candidate passes Order 3", |world, _| {
            let base = rev('1', 'a');
            let cand = rev('2', 'b');
            let harness = StoreHarness::new(&base);
            seed_promoted_main(&harness, &base, &cand);
            let git = FnPort::new(|req: GitRequest| match req {
                GitRequest::FetchAndStage { event, healthy, .. } => {
                    Ok(GitResponse::Staged(Staged {
                        source_oid: event.after_oid,
                        head: healthy,
                        candidate: cand.clone(),
                    }))
                }
                GitRequest::Promote { candidate, .. } => Ok(GitResponse::Observed(candidate)),
                _ => Err(GuardianError::Contract),
            });
            let suites = FnPort::new(|v: Verify| {
                Ok(Receipt {
                    verified: v,
                    outcome: Ok(()),
                })
            });
            let rc = BranchGuardian::new(
                "roachmaster/homelab",
                "homelab",
                BranchGuardianConfig::Rc,
                &git,
                &suites,
                &harness.store,
            );
            world.decision = Some(
                rc.evaluate(BranchPublished {
                    repository: "roachmaster/homelab".into(),
                    ref_name: "refs/heads/main".into(),
                    before_oid: base.oid.clone(),
                    after_oid: cand.oid.clone(),
                })
                .map_err(|e| format!("{e:?}"))?,
            );
            Ok(())
        })
        .when("the candidate fails Order 3", |world, _| {
            let base = rev('1', 'a');
            let cand = rev('2', 'b');
            let harness = StoreHarness::new(&base);
            seed_promoted_main(&harness, &base, &cand);
            let art = harness
                .store
                .store_artifact("application/json", b"{\"ok\":false}")
                .map_err(|e| format!("{e:?}"))?;
            let git = FnPort::new(|req: GitRequest| match req {
                GitRequest::FetchAndStage { event, .. } => Ok(GitResponse::Staged(Staged {
                    source_oid: event.after_oid,
                    head: cand.clone(),
                    candidate: cand.clone(),
                })),
                GitRequest::CompareAndSwapReset { healthy, .. } => {
                    Ok(GitResponse::Observed(healthy))
                }
                _ => Err(GuardianError::Contract),
            });
            let suites = FnPort::new(|v: Verify| {
                Ok(Receipt {
                    verified: v,
                    outcome: Err(GateFailure {
                        repro_target: "rc-smoke".into(),
                        summary: "order-3 failed".into(),
                        artifact_sha256: art.clone(),
                    }),
                })
            });
            let rc = BranchGuardian::new(
                "roachmaster/homelab",
                "homelab",
                BranchGuardianConfig::Rc,
                &git,
                &suites,
                &harness.store,
            );
            world.decision = Some(
                rc.evaluate(BranchPublished {
                    repository: "roachmaster/homelab".into(),
                    ref_name: "refs/heads/main".into(),
                    before_oid: base.oid.clone(),
                    after_oid: cand.oid.clone(),
                })
                .map_err(|e| format!("{e:?}"))?,
            );
            Ok(())
        })
        .when("the culprit is still the main tip", |world, _| {
            let base = rev('1', 'a');
            let cand = rev('2', 'b');
            let reverted = rev('3', 'a');
            let harness = StoreHarness::new(&base);
            seed_promoted_main(&harness, &base, &cand);
            let art = harness
                .store
                .store_artifact("application/json", b"{\"ok\":false}")
                .map_err(|e| format!("{e:?}"))?;
            let rc_git = FnPort::new(|req: GitRequest| match req {
                GitRequest::FetchAndStage { event, .. } => Ok(GitResponse::Staged(Staged {
                    source_oid: event.after_oid,
                    head: cand.clone(),
                    candidate: cand.clone(),
                })),
                GitRequest::CompareAndSwapReset { healthy, .. } => {
                    Ok(GitResponse::Observed(healthy))
                }
                _ => Err(GuardianError::Contract),
            });
            let fail_suites = FnPort::new(|v: Verify| {
                Ok(Receipt {
                    verified: v,
                    outcome: Err(GateFailure {
                        repro_target: "rc-smoke".into(),
                        summary: "order-3 failed".into(),
                        artifact_sha256: art.clone(),
                    }),
                })
            });
            let rc = BranchGuardian::new(
                "roachmaster/homelab",
                "homelab",
                BranchGuardianConfig::Rc,
                &rc_git,
                &fail_suites,
                &harness.store,
            );
            rc.evaluate(BranchPublished {
                repository: "roachmaster/homelab".into(),
                ref_name: "refs/heads/main".into(),
                before_oid: base.oid.clone(),
                after_oid: cand.oid.clone(),
            })
            .unwrap();
            let excise_git = FnPort::new(|req: GitRequest| match req {
                GitRequest::FetchAndStage { event, .. } => Ok(GitResponse::Staged(Staged {
                    source_oid: event.after_oid,
                    head: cand.clone(),
                    candidate: cand.clone(),
                })),
                GitRequest::TreeExactRevertCommit { .. } => {
                    Ok(GitResponse::Observed(reverted.clone()))
                }
                GitRequest::Promote { candidate, .. } => Ok(GitResponse::Observed(candidate)),
                _ => Err(GuardianError::Contract),
            });
            let pass_suites = FnPort::new(|v: Verify| {
                Ok(Receipt {
                    verified: v,
                    outcome: Ok(()),
                })
            });
            let main_g = BranchGuardian::new(
                "roachmaster/homelab",
                "homelab",
                BranchGuardianConfig::Main,
                &excise_git,
                &pass_suites,
                &harness.store,
            );
            world.decision = Some(
                main_g
                    .evaluate_excise(ExciseNotice {
                        defect_id: Uuid::from_u128(1),
                        culprit_oid: cand.oid.clone(),
                        rc_healthy_oid: base.oid.clone(),
                        rc_healthy_tree_sha: base.tree.clone(),
                        author_agent: "codex".into(),
                    })
                    .map_err(|e| format!("{e:?}"))?,
            );

            // Slice 6 Main QuarantinePrecheck over the same PgGuardianStore!
            let repair = rev('4', 'c');
            let precheck_orders = Mutex::new(Vec::new());
            let precheck_git = FnPort::new(|req: GitRequest| match req {
                GitRequest::InspectRef { event, healthy, .. }
                | GitRequest::FetchAndStage { event, healthy, .. } => {
                    Ok(GitResponse::Staged(Staged {
                        source_oid: event.after_oid,
                        head: healthy,
                        candidate: repair.clone(),
                    }))
                }
                GitRequest::Promote { candidate, .. } => Ok(GitResponse::Observed(candidate)),
                _ => Err(GuardianError::Contract),
            });
            let precheck_suites = FnPort::new(|v: Verify| {
                precheck_orders.lock().unwrap().push(v.order);
                Ok(Receipt {
                    verified: v,
                    outcome: Ok(()),
                })
            });
            let precheck_g = BranchGuardian::new(
                "roachmaster/homelab",
                "homelab",
                BranchGuardianConfig::Main,
                &precheck_git,
                &precheck_suites,
                &harness.store,
            );
            let promoted = precheck_g
                .evaluate(BranchPublished {
                    repository: "roachmaster/homelab".into(),
                    ref_name: "refs/heads/feature/codex".into(),
                    before_oid: reverted.oid.clone(),
                    after_oid: repair.oid.clone(),
                })
                .map_err(|e| format!("{e:?}"))?;
            ensure(
                matches!(promoted, Decision::Promoted(_)),
                "expected precheck promotion",
            )?;
            ensure(
                *precheck_orders.lock().unwrap()
                    == vec![
                        VerificationOrder::RcExternalBrowserE2e,
                        VerificationOrder::MainEmbeddedE2e,
                    ],
                "expected Order 3 precheck before Order 2 via PgGuardianStore",
            )?;
            Ok(())
        })
        .when("the receipt matches the staged candidate", |world, _| {
            let base = rev('1', 'a');
            let cand = rev('2', 'b');
            let harness = StoreHarness::new(&base);
            seed_promoted_main(&harness, &base, &cand);
            let git = FnPort::new(|req: GitRequest| match req {
                GitRequest::FetchAndStage { event, healthy, .. }
                | GitRequest::InspectRef { event, healthy, .. } => {
                    Ok(GitResponse::Staged(Staged {
                        source_oid: event.after_oid,
                        head: healthy,
                        candidate: cand.clone(),
                    }))
                }
                GitRequest::Promote { candidate, .. } => Ok(GitResponse::Observed(candidate)),
                _ => Err(GuardianError::Contract),
            });
            let suites = FnPort::new(|v: Verify| {
                Ok(Receipt {
                    verified: v,
                    outcome: Ok(()),
                })
            });
            let rc = BranchGuardian::new(
                "roachmaster/homelab",
                "homelab",
                BranchGuardianConfig::Rc,
                &git,
                &suites,
                &harness.store,
            );
            rc.evaluate(BranchPublished {
                repository: "roachmaster/homelab".into(),
                ref_name: "refs/heads/main".into(),
                before_oid: base.oid.clone(),
                after_oid: cand.oid.clone(),
            })
            .unwrap();
            let rel = BranchGuardian::new(
                "roachmaster/homelab",
                "homelab",
                BranchGuardianConfig::Release,
                &git,
                &suites,
                &harness.store,
            );
            world.decision = Some(
                rel.evaluate(BranchPublished {
                    repository: "roachmaster/homelab".into(),
                    ref_name: "refs/heads/rc".into(),
                    before_oid: base.oid.clone(),
                    after_oid: cand.oid.clone(),
                })
                .map_err(|e| format!("{e:?}"))?,
            );
            Ok(())
        })
        .when("no qualifying receipt exists", |world, _| {
            let base = rev('1', 'a');
            let cand = rev('2', 'b');
            let harness = StoreHarness::new(&base);
            let git = FnPort::new(|req: GitRequest| match req {
                GitRequest::InspectRef { event, healthy, .. } => Ok(GitResponse::Staged(Staged {
                    source_oid: event.after_oid,
                    head: healthy,
                    candidate: cand.clone(),
                })),
                _ => Err(GuardianError::Contract),
            });
            let suites = FnPort::new(|v: Verify| {
                Ok(Receipt {
                    verified: v,
                    outcome: Ok(()),
                })
            });
            let rel = BranchGuardian::new(
                "roachmaster/homelab",
                "homelab",
                BranchGuardianConfig::Release,
                &git,
                &suites,
                &harness.store,
            );
            world.decision = Some(
                rel.evaluate(BranchPublished {
                    repository: "roachmaster/homelab".into(),
                    ref_name: "refs/heads/rc".into(),
                    before_oid: base.oid.clone(),
                    after_oid: cand.oid.clone(),
                })
                .map_err(|e| format!("{e:?}"))?,
            );
            Ok(())
        })
        .then(
            "the guardian advances rc to the verified revision",
            |world, _| {
                ensure(
                    matches!(world.decision, Some(Decision::Promoted(_))),
                    "expected rc promotion via PgGuardianStore",
                )
            },
        )
        .then(
            "the guardian resets rc to its healthy anchor and files a defect and an excise notice",
            |world, _| {
                ensure(
                    matches!(world.decision, Some(Decision::Quarantined { .. })),
                    "expected rc quarantine via PgGuardianStore",
                )
            },
        )
        .then(
            "the guardian restores the rc healthy tree and wakes workspaces",
            |world, _| {
                ensure(
                    matches!(world.decision, Some(Decision::Excised { .. })),
                    "expected excision via PgGuardianStore",
                )
            },
        )
        .then(
            "the promoter advances release and emits the ready event",
            |world, _| {
                ensure(
                    matches!(world.decision, Some(Decision::Promoted(_))),
                    "expected release promotion via PgGuardianStore",
                )
            },
        )
        .then("the promoter refuses the promotion", |world, _| {
            ensure(
                matches!(world.decision, Some(Decision::Refused { .. })),
                "expected refusal via PgGuardianStore",
            )
        });
    let report = verify(
        include_str!("../features/branch_guardian_slice5.feature"),
        &steps,
    )
    .unwrap();
    assert_eq!(report.scenarios, 5);
}
