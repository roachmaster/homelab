use super::*;
use crate::publication::external_delivery::{
    BranchUpsert, DeliveryStoreError, ExternalDeliveryLease, ExternalDeliveryStorePort,
};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};

const BRANCH: &str = "feature/codex";
const PROFILE: &str = "codex-primary";
const EPOCH: i64 = 19;

#[derive(Debug, PartialEq)]
enum BranchEffect {
    Acquire,
    CheckOwner,
    Release {
        reason: String,
        remote_pr_absent: bool,
        commit: Option<String>,
    },
}

#[derive(Default)]
struct State {
    claims: usize,
    renewals: usize,
    expire_after: Option<usize>,
    blocked_by_other: bool,
    valid_owner: bool,
    release_error: bool,
    checkpoints: Vec<Value>,
    next_claim: Option<(i64, String)>,
    effects: Vec<BranchEffect>,
}

struct Store {
    pending: bool,
    lease: ExternalDeliveryLease,
    state: Rc<RefCell<State>>,
}

impl ExternalDeliveryStorePort for Store {
    fn claim(
        &mut self,
        worker_id: &str,
    ) -> Result<Option<ExternalDeliveryLease>, DeliveryStoreError> {
        assert_eq!(worker_id, "worker-1");
        self.state.borrow_mut().claims += 1;
        Ok(std::mem::take(&mut self.pending).then(|| self.lease.clone()))
    }

    fn renew(&mut self, lease: &ExternalDeliveryLease) -> Result<Value, DeliveryStoreError> {
        assert_eq!(lease, &self.lease);
        let mut state = self.state.borrow_mut();
        state.renewals += 1;
        Ok(json!(state
            .expire_after
            .is_none_or(|limit| state.renewals <= limit)))
    }

    fn checkpoint(
        &mut self,
        lease: &ExternalDeliveryLease,
        result: &Value,
    ) -> Result<Value, DeliveryStoreError> {
        assert_eq!(lease, &self.lease);
        let mut state = self.state.borrow_mut();
        assert!(state
            .expire_after
            .is_none_or(|limit| state.renewals <= limit));
        state.checkpoints.push(result.clone());
        if let Some((generation, token)) = state.next_claim.take() {
            assert_eq!(result["status"], "pending");
            self.lease.generation = generation;
            self.lease.token = token;
            self.lease.request["previous_receipt"] = result["receipt"].clone();
            self.lease.request["observation_only"] = json!(false);
            self.pending = true;
        }
        Ok(json!({"recorded": true}))
    }

    fn agent_branch_acquire(
        &mut self,
        project_alias: &str,
        agent_profile: &str,
        branch_name: &str,
        branch_scope: &str,
        workflow_id: &str,
        root_task_id: &str,
        task_id: &str,
    ) -> Result<Value, DeliveryStoreError> {
        assert_eq!(
            (project_alias, agent_profile, workflow_id),
            ("homelab", PROFILE, PREPARE)
        );
        assert_eq!(branch_name, BRANCH);
        assert_eq!(
            branch_scope,
            crate::worker::agent_branch::branch_scope_for_branch(BRANCH).unwrap()
        );
        assert_eq!((root_task_id, task_id), (CORRELATION, ACTION));
        let mut state = self.state.borrow_mut();
        state.effects.push(BranchEffect::Acquire);
        Ok(json!({"acquired": !state.blocked_by_other, "reservation_epoch": EPOCH}))
    }

    fn agent_branch_verify_owner(
        &mut self,
        project_alias: &str,
        agent_profile: &str,
        workflow_id: &str,
        expected_epoch: i64,
    ) -> Result<Value, DeliveryStoreError> {
        assert_eq!(
            (project_alias, agent_profile, workflow_id),
            ("homelab", PROFILE, PREPARE)
        );
        assert_eq!(expected_epoch, EPOCH);
        let mut state = self.state.borrow_mut();
        state.effects.push(BranchEffect::CheckOwner);
        Ok(json!({"valid": state.valid_owner}))
    }

    fn agent_branch_upsert(
        &mut self,
        _project_alias: &str,
        _agent_profile: &str,
        _branch_name: &str,
        _branch_scope: &str,
        _upsert: &BranchUpsert,
    ) -> Result<Value, DeliveryStoreError> {
        panic!("unexpected branch cache update")
    }

    fn agent_branch_release(
        &mut self,
        project_alias: &str,
        agent_profile: &str,
        workflow_id: &str,
        expected_epoch: i64,
        release_reason: &str,
        remote_open_pr_confirmed_none: bool,
        merge_commit: Option<&str>,
    ) -> Result<Value, DeliveryStoreError> {
        assert_eq!(
            (project_alias, agent_profile, workflow_id),
            ("homelab", PROFILE, PREPARE)
        );
        assert_eq!(expected_epoch, EPOCH);
        self.state.borrow_mut().effects.push(BranchEffect::Release {
            reason: release_reason.to_string(),
            remote_pr_absent: remote_open_pr_confirmed_none,
            commit: merge_commit.map(str::to_string),
        });
        if release_reason == "merged" {
            assert_eq!(
                self.state.borrow().checkpoints.last().unwrap()["status"],
                "merged"
            );
        }
        if self.state.borrow().release_error {
            return Err(DeliveryStoreError::Store("cleanup unavailable".into()));
        }
        Ok(json!({"released": true}))
    }
}

fn scoped_request(mut request: Value) -> Value {
    request["agent_profile"] = json!(PROFILE);
    request["source_branch"] = json!(BRANCH);
    request["root_task_id"] = json!(CORRELATION);
    request["source_task_id"] = json!(ACTION);
    request
}

fn worker(
    fixture: &DeliveryFixture,
    kind: &str,
    mut request: Value,
    state: State,
) -> (ExternalDeliveryWorker, Rc<RefCell<State>>) {
    request["workflow_id"] = json!("untrusted request workflow value");
    request["project_alias"] = json!("unconfigured request project");
    request["action_id"] = json!("untrusted request action value");
    let state = Rc::new(RefCell::new(state));
    let store = Store {
        pending: true,
        lease: ExternalDeliveryLease {
            action_id: if kind == "cancel" { CANCEL } else { ACTION }.to_string(),
            workflow_id: PREPARE.to_string(),
            project_alias: "homelab".to_string(),
            kind: kind.to_string(),
            generation: 7,
            token: "exact-lease-token".to_string(),
            lease_until: "2026-12-03T12:00:00Z".to_string(),
            request,
        },
        state: state.clone(),
    };
    let config = fixture.port.config.clone();
    let ci = Box::new(fixture.ci.clone());
    let mut delivery =
        TrustedDeliveryPort::new(config, ci, Box::new(fixture.commands.clone()), None);
    delivery.set_main_defect_check(|_, _| Ok(false));
    (
        ExternalDeliveryWorker {
            dao: Rc::new(RefCell::new(Box::new(store))),
            delivery,
            worker_id: "worker-1".to_string(),
            stop: Arc::new(AtomicBool::new(false)),
        },
        state,
    )
}

#[test]
fn worker_checkpoints_the_configured_source_on_the_claimed_lease() {
    let fixture = DeliveryFixture::new();
    fixture.main(BASE);
    let (mut worker, state) = worker(&fixture, "source", json!({}), State::default());
    assert!(worker.run_once().unwrap());
    assert!(!worker.run_once().unwrap());

    let state = state.borrow();
    assert_eq!(state.claims, 2);
    assert_eq!(state.renewals, 2);
    assert_eq!(state.checkpoints.len(), 1);
    assert_eq!(state.checkpoints[0]["status"], "passed");
    assert_eq!(
        state.checkpoints[0]["receipt"],
        json!({"base_revision": BASE})
    );
    assert!(state.effects.is_empty());
    fixture.assert_finished();
}

#[test]
fn worker_distinguishes_remote_outage_from_invalid_source() {
    for (unavailable, status) in [(true, "pending"), (false, "failed")] {
        let fixture = DeliveryFixture::new();
        let prior = json!({"queue_id":7,"correlation_id":CORRELATION});
        if unavailable {
            fixture.enqueue(CommandStep {
                argv: [
                    "/usr/bin/gh",
                    "api",
                    "--method",
                    "GET",
                    "repos/lrocha/homelab/git/ref/heads/main",
                ]
                .into_iter()
                .map(str::to_string)
                .collect(),
                input: None,
                timeout: 30.0,
                response: Err(PublicationError::new("connection_unavailable")),
            });
        } else {
            fixture.api(
                "GET",
                "git/ref/heads/main",
                None,
                json!({"ref": "refs/heads/main", "object": {"type":"tag","sha":BASE}}),
            );
        }
        let (mut worker, state) = worker(
            &fixture,
            "source",
            json!({"previous_receipt": prior}),
            State::default(),
        );
        assert!(worker.run_once().unwrap());

        let state = state.borrow();
        assert_eq!(state.checkpoints.len(), 1);
        assert_eq!(state.checkpoints[0]["status"], status);
        assert_eq!(
            state.checkpoints[0]["receipt"],
            if unavailable { prior } else { json!({}) }
        );
        assert!(state.effects.is_empty());
        fixture.assert_finished();
    }
}

#[test]
fn worker_abandons_a_stopped_or_expired_delivery_without_checkpointing() {
    for (stopped, expire_after) in [(true, 0), (false, 0), (false, 1)] {
        let fixture = DeliveryFixture::new();
        if expire_after == 1 {
            fixture.main(BASE);
        }
        let (mut worker, state) = worker(
            &fixture,
            "source",
            json!({}),
            State {
                expire_after: Some(expire_after),
                ..State::default()
            },
        );
        worker.stop.store(stopped, Ordering::SeqCst);
        assert_eq!(worker.run_once().unwrap_err(), "LeaseLost");
        let state = state.borrow();
        assert!(state.checkpoints.is_empty());
        assert!(state.effects.is_empty());
        fixture.assert_finished();
    }
}

#[test]
fn branch_blocker_defers_the_claim_and_a_stale_owner_cannot_merge() {
    for (blocked_by_other, status, effects) in [
        (true, "pending", vec![BranchEffect::Acquire]),
        (
            false,
            "failed",
            vec![BranchEffect::Acquire, BranchEffect::CheckOwner],
        ),
    ] {
        let fixture = DeliveryFixture::new();
        let mut request = scoped_request(valid_merge());
        let prior = json!({"old_observation": "retained"});
        request["previous_receipt"] = prior.clone();
        let (mut worker, state) = worker(
            &fixture,
            "merge",
            request,
            State {
                blocked_by_other,
                ..State::default()
            },
        );
        assert!(worker.run_once().unwrap());

        let state = state.borrow();
        assert_eq!(state.effects, effects);
        assert_eq!(state.checkpoints.len(), 1);
        assert_eq!(state.checkpoints[0]["status"], status);
        assert_eq!(
            state.checkpoints[0]["receipt"],
            if blocked_by_other { prior } else { json!({}) }
        );
        fixture.assert_finished();
    }
}

#[test]
fn worker_releases_the_branch_only_when_main_contains_the_verified_candidate() {
    for (already_merged, status) in [(true, "merged"), (false, "main_changed")] {
        let fixture = DeliveryFixture::new();
        fixture.main(ADVANCED);
        fixture.fetch_main(ADVANCED);
        fixture.git(
            Some(fixture.canonical()),
            &[
                "rev-list",
                "--max-count=1",
                "--count",
                CANDIDATE,
                "--not",
                ADVANCED,
            ],
            None,
            Ok(if already_merged {
                b"0\n".to_vec()
            } else {
                b"1\n".to_vec()
            }),
        );
        let (mut worker, state) = worker(
            &fixture,
            "merge",
            scoped_request(valid_merge()),
            State {
                valid_owner: true,
                ..State::default()
            },
        );
        assert!(worker.run_once().unwrap());

        let state = state.borrow();
        let mut expected = vec![BranchEffect::Acquire, BranchEffect::CheckOwner];
        if already_merged {
            expected.push(BranchEffect::Release {
                reason: "merged".to_string(),
                remote_pr_absent: true,
                commit: Some(CANDIDATE.to_string()),
            });
        }
        assert_eq!(state.effects, expected);
        assert_eq!(state.checkpoints.len(), 1);
        assert_eq!(state.checkpoints[0]["status"], status);
        assert_eq!(state.checkpoints[0]["receipt"]["workflow_id"], PREPARE);
        assert_eq!(state.checkpoints[0]["receipt"]["observed_main"], ADVANCED);
        fixture.assert_finished();
    }
}

#[test]
fn worker_cancellation_retains_the_reservation_until_queue_removal_is_proven() {
    for (ack, status) in [(false, "pending"), (true, "cancelled")] {
        let fixture = DeliveryFixture::new();
        let submission = fixture.port.config.spool_root.join(ACTION);
        std::fs::create_dir_all(&submission).unwrap();
        durable_json(
            &fixture.action_path("jenkins.json"),
            &json!({"post_started":true,"queue_id":7}),
            0o600,
        )
        .unwrap();
        fixture.observation(vec![], vec![]);
        fixture.ci.push_cancelled(Ok(ack));
        let (mut worker, state) = worker(
            &fixture,
            "cancel",
            scoped_request(cancel_request()),
            State::default(),
        );
        assert!(worker.run_once().unwrap());

        let state = state.borrow();
        let mut expected = vec![BranchEffect::Acquire];
        if ack {
            expected.push(BranchEffect::Release {
                reason: "cancelled".to_string(),
                remote_pr_absent: true,
                commit: None,
            });
            assert_eq!(state.checkpoints[0]["receipt"]["process_started"], false);
        }
        assert_eq!(state.effects, expected);
        assert_eq!(state.checkpoints.len(), 1);
        assert_eq!(state.checkpoints[0]["status"], status);
        assert_eq!(state.checkpoints[0]["receipt"]["target_action_id"], ACTION);
        let marker: Value =
            serde_json::from_slice(&std::fs::read(submission.join("cancelled")).unwrap()).unwrap();
        assert_eq!(marker["cancel_action_id"], CANCEL);
        fixture.assert_finished();
    }
}

#[test]
fn lease_loss_after_terminal_observation_leaves_the_branch_reservation_untouched() {
    for (kind, request) in [("merge", valid_merge()), ("cancel", cancel_request())] {
        let fixture = DeliveryFixture::new();
        let mut expected = vec![BranchEffect::Acquire];
        if kind == "merge" {
            fixture.main(CANDIDATE);
            expected.push(BranchEffect::CheckOwner);
        } else {
            fixture.observation(vec![], vec![]);
        }
        let (mut worker, state) = worker(
            &fixture,
            kind,
            scoped_request(request),
            State {
                expire_after: Some(2),
                valid_owner: true,
                ..State::default()
            },
        );
        assert_eq!(worker.run_once().unwrap_err(), "LeaseLost");

        let state = state.borrow();
        assert_eq!(state.renewals, 3);
        assert_eq!(state.effects, expected);
        assert!(state.checkpoints.is_empty());
        fixture.assert_finished();
    }
}

#[test]
fn inconclusive_ancestry_keeps_the_merge_pending_without_releasing_or_writing() {
    for observation in [
        Err(PublicationError::new("git_object_unavailable")),
        Ok(b"invalid count\n".to_vec()),
    ] {
        let fixture = DeliveryFixture::new();
        fixture.main(ADVANCED);
        fixture.fetch_main(ADVANCED);
        fixture.git(
            Some(fixture.canonical()),
            &[
                "rev-list",
                "--max-count=1",
                "--count",
                CANDIDATE,
                "--not",
                ADVANCED,
            ],
            None,
            observation,
        );
        let (mut worker, state) = worker(
            &fixture,
            "merge",
            scoped_request(valid_merge()),
            State {
                valid_owner: true,
                ..State::default()
            },
        );
        assert!(worker.run_once().unwrap());
        let state = state.borrow();
        assert_eq!(
            state.effects,
            [BranchEffect::Acquire, BranchEffect::CheckOwner]
        );
        assert_eq!(state.checkpoints.len(), 1);
        assert_eq!(state.checkpoints[0]["status"], "pending");
        fixture.assert_finished();
    }
}

#[test]
fn open_order_three_defect_holds_external_main_merge_before_any_push() {
    let fixture = DeliveryFixture::new();
    fixture.main(BASE);
    let mut request = scoped_request(valid_merge());
    request["verification"]["branch_scope"] =
        json!(crate::worker::agent_branch::branch_scope_for_branch(BRANCH).unwrap());
    let (mut worker, state) = worker(
        &fixture,
        "merge",
        request,
        State {
            valid_owner: true,
            ..State::default()
        },
    );
    worker.delivery.set_main_defect_check(|project, branch| {
        assert_eq!(project, "homelab");
        assert_eq!(branch, Some("refs/heads/feature/codex"));
        Ok(true)
    });

    assert!(worker.run_once().unwrap());
    let state = state.borrow();
    assert_eq!(state.checkpoints[0]["status"], "pending");
    assert!(state.checkpoints[0]["summary"]
        .as_str()
        .unwrap()
        .contains("Order-3"));
    assert_eq!(
        state.effects,
        [BranchEffect::Acquire, BranchEffect::CheckOwner]
    );
    fixture.assert_finished();
}

#[test]
fn reobserved_merge_keeps_its_action_and_publishes_same_candidate_on_a_fresh_write_lease() {
    let fixture = DeliveryFixture::new();
    fixture.main(BASE);
    let mut request = scoped_request(valid_merge());
    request["observation_only"] = json!(true);
    let (mut worker, state) = worker(
        &fixture,
        "merge",
        request,
        State {
            valid_owner: true,
            next_claim: Some((8, "fresh-write-lease".into())),
            ..State::default()
        },
    );
    assert!(worker.run_once().unwrap());
    fixture.assert_finished();
    let first = state.borrow().checkpoints[0].clone();
    assert_eq!(first["receipt"]["observed_unchanged_main"], BASE);
    assert_eq!(first["receipt"]["candidate_commit"], CANDIDATE);
    assert_eq!(
        state.borrow().effects,
        vec![BranchEffect::Acquire, BranchEffect::CheckOwner]
    );

    fixture.main(BASE);
    fixture.git(
        Some(fixture.canonical()),
        &["rev-parse", &format!("{CANDIDATE}^{{tree}}")],
        None,
        Ok(TREE.as_bytes().to_vec()),
    );
    fixture.git(
        Some(fixture.canonical()),
        &[
            "-c",
            "credential.helper=!/usr/bin/gh auth git-credential",
            "push",
            "--porcelain",
            "--no-verify",
            "--",
            REMOTE,
            &format!("{CANDIDATE}:refs/heads/forge/external-candidate-{PREPARE}"),
        ],
        None,
        Ok(vec![]),
    );
    fixture.api(
        "GET",
        &format!("git/commits/{CANDIDATE}"),
        None,
        json!({"sha":CANDIDATE,"tree":{"sha":TREE}}),
    );
    fixture.main(BASE);
    fixture.update_main();
    fixture.main(CANDIDATE);
    assert!(worker.run_once().unwrap());
    assert!(!worker.run_once().unwrap());
    let state = state.borrow();
    assert_eq!(state.checkpoints.len(), 2);
    assert_eq!(state.checkpoints[1]["status"], "merged");
    assert_eq!(state.checkpoints[1]["receipt"]["merge_commit"], CANDIDATE);
    assert_eq!(
        state
            .effects
            .iter()
            .filter(|e| matches!(e, BranchEffect::Release { .. }))
            .count(),
        1
    );
    fixture.assert_finished();
}

#[test]
fn a_transport_failure_or_branch_wait_cannot_reaffirm_an_older_merge_observation() {
    for busy in [true, false] {
        let fixture = DeliveryFixture::new();
        let mut request = scoped_request(valid_merge());
        request["previous_receipt"] = json!({"candidate_commit":CANDIDATE,"expected_main":BASE,
            "observed_unchanged_main":BASE,"observation_generation":6});
        if !busy {
            fixture.enqueue(CommandStep {
                argv: vec![
                    "/usr/bin/gh",
                    "api",
                    "--method",
                    "GET",
                    "repos/lrocha/homelab/git/ref/heads/main",
                ]
                .into_iter()
                .map(str::to_owned)
                .collect(),
                input: None,
                response: Err(PublicationError::new("fixture_transport").into()),
                timeout: 30.0,
            });
        }
        let (mut worker, state) = worker(
            &fixture,
            "merge",
            request,
            State {
                blocked_by_other: busy,
                valid_owner: true,
                ..State::default()
            },
        );
        assert!(worker.run_once().unwrap());
        let state = state.borrow();
        assert_eq!(state.checkpoints.len(), 1);
        assert_eq!(state.checkpoints[0]["status"], "pending");
        let receipt = &state.checkpoints[0]["receipt"];
        assert_eq!(receipt["candidate_commit"], CANDIDATE);
        assert!(receipt.get("observation_generation").is_none());
        assert!(receipt.get("observed_unchanged_main").is_none());
        fixture.assert_finished();
    }
}

#[test]
fn expired_merge_observer_cannot_write_or_reserve_a_workspace_even_with_writable_input() {
    for head in [BASE, CANDIDATE] {
        let fixture = DeliveryFixture::new();
        fixture.main(head);
        let mut request = scoped_request(valid_merge());
        request["observation_only"] = json!(false);
        let (mut worker, state) = worker(
            &fixture,
            "expired_merge_observation",
            request,
            State::default(),
        );
        assert!(worker.run_once().unwrap());
        let state = state.borrow();
        assert!(state.effects.is_empty());
        assert_eq!(state.checkpoints.len(), 1);
        let result = &state.checkpoints[0];
        assert_eq!(result["receipt"]["candidate_commit"], CANDIDATE);
        if head == BASE {
            assert_eq!(result["status"], "pending");
            assert_eq!(result["receipt"]["observed_unchanged_main"], BASE);
            assert_eq!(result["receipt"]["observation_generation"], 7);
        } else {
            assert_eq!(result["status"], "merged");
        }
        fixture.assert_finished();
    }
}

#[test]
fn losing_cleanup_after_confirmed_main_keeps_the_durable_merge_receipt() {
    let fixture = DeliveryFixture::new();
    fixture.main(CANDIDATE);
    let (mut worker, state) = worker(
        &fixture,
        "merge",
        scoped_request(valid_merge()),
        State {
            release_error: true,
            valid_owner: true,
            ..Default::default()
        },
    );
    assert!(worker
        .run_once()
        .unwrap_err()
        .contains("branch reconciliation pending"));
    assert_eq!(state.borrow().checkpoints.len(), 1);
    assert_eq!(
        state.borrow().checkpoints[0]["receipt"]["merge_commit"],
        CANDIDATE
    );
    assert!(!worker.run_once().unwrap());
    fixture.assert_finished();
}
