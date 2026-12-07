//! In-memory release turns only: no actor, database, services or deployment proof.
use super::*;
use crate::publication::delivery_stores::{ReleaseRefAttempt, ReleaseRefOutcome, ReleaseRefTarget};
use serde_json::json;
use std::{collections::VecDeque, sync::Mutex};

#[path = "release_actor_workflow_tests.rs"]
mod actor_workflow;

#[derive(Clone, Copy)]
enum Persistence {
    Ack,
    Refused,
    Error,
    AckThenStop,
}
struct State {
    queue: VecDeque<Value>,
    active: Option<Value>,
    claimed: Vec<String>,
    finishes: Vec<(String, String, Value, String)>,
    start_admissions: VecDeque<bool>,
    checkpoint_allowed: Option<bool>,
    checkpoints: Vec<Value>,
    renew: bool,
    persistence: Persistence,
    fail_lease_after_actor: bool,
    stop_after_actor: bool,
    stop: Arc<AtomicBool>,
}
struct Store(Arc<Mutex<State>>);
impl DeliveryStorePort for Store {
    fn delivery_available(&self, _: &str) -> Result<bool, ProviderError> {
        panic!("unused")
    }
    fn delivery_claim(&self, _: &str) -> Result<Option<Value>, ProviderError> {
        panic!("unused")
    }
    fn delivery_renew(&self, _: &Value) -> Result<bool, ProviderError> {
        panic!("unused")
    }
    fn delivery_start_allowed(&self, _: &Value) -> Result<bool, ProviderError> {
        panic!("unused")
    }
    fn delivery_checkpoint(&self, _: &Value, _: &Value) -> Result<bool, ProviderError> {
        panic!("unused")
    }
    fn delivery_finish(
        &self,
        _: &Value,
        _: &str,
        _: &Value,
        _: &str,
    ) -> Result<bool, ProviderError> {
        panic!("unused")
    }
    fn delivery_project_head(&self, _: &str) -> Result<Option<Value>, ProviderError> {
        panic!("unused")
    }
    fn delivery_observe(
        &self,
        _: &str,
        _: &str,
        _: &str,
        _: &str,
        _: Option<&str>,
    ) -> Result<Value, ProviderError> {
        panic!("unused")
    }
    fn record_release_candidate(
        &self,
        _: crate::publication::delivery_stores::ObservedReleaseCandidate<'_>,
    ) -> Result<bool, ProviderError> {
        unreachable!("unexpected release observation")
    }
    fn observe_release_head(
        &self,
        _: &str,
        _: &str,
        _: &str,
        _: bool,
    ) -> Result<bool, ProviderError> {
        unreachable!("unexpected build observation")
    }
    fn next_release_ref(
        &self,
        _: &str,
        _: &str,
    ) -> Result<Option<ReleaseRefTarget>, ProviderError> {
        panic!("unexpected release lookup")
    }
    fn claim_release_ref(&self, _: &ReleaseRefAttempt<'_>) -> Result<bool, ProviderError> {
        panic!("unexpected release source claim")
    }
    fn finish_release_ref(
        &self,
        _: &ReleaseRefAttempt<'_>,
        _: Option<&str>,
        _: ReleaseRefOutcome,
    ) -> Result<bool, ProviderError> {
        panic!("unexpected release source settlement")
    }
    fn delivery_release_claim(&self, _: &str) -> Result<Option<Value>, ProviderError> {
        let mut s = self.0.lock().unwrap();
        assert!(
            s.active.is_none(),
            "next claim must follow durable lease closure"
        );
        let job = s.queue.pop_front();
        if let Some(job) = &job {
            let id = job["release_id"].as_str().unwrap().to_string();
            s.active = Some(job.clone());
            s.claimed.push(id);
        }
        Ok(job)
    }
    fn delivery_release_renew(&self, job: &Value) -> Result<bool, ProviderError> {
        let s = self.0.lock().unwrap();
        Ok(s.renew && s.active.as_ref() == Some(job))
    }
    fn delivery_release_start_allowed(&self, job: &Value) -> Result<bool, ProviderError> {
        let mut state = self.0.lock().unwrap();
        assert_eq!(state.active.as_ref(), Some(job));
        Ok(state.start_admissions.pop_front().unwrap_or(true))
    }
    fn delivery_release_checkpoint(
        &self,
        job: &Value,
        request: &Value,
    ) -> Result<bool, ProviderError> {
        let mut state = self.0.lock().unwrap();
        assert_eq!(state.active.as_ref(), Some(job));
        assert!(state.renew);
        let allowed = state.checkpoint_allowed.expect("unexpected checkpoint");
        if allowed {
            state.checkpoints.push(request.clone());
        }
        Ok(allowed)
    }
    fn delivery_release_finish(
        &self,
        job: &Value,
        status: &str,
        receipt: &Value,
        summary: &str,
    ) -> Result<bool, ProviderError> {
        let mut s = self.0.lock().unwrap();
        assert_eq!(
            s.active.as_ref(),
            Some(job),
            "finish must retain exact claimed token/generation/scope"
        );
        match s.persistence {
            Persistence::Error => {
                return Err(ProviderError::Other("persistence unavailable".into()))
            }
            Persistence::Refused => return Ok(false),
            _ => {}
        }
        s.finishes.push((
            job["release_id"].as_str().unwrap().into(),
            status.into(),
            receipt.clone(),
            summary.into(),
        ));
        s.active = None;
        if matches!(s.persistence, Persistence::AckThenStop) {
            s.stop.store(true, Ordering::SeqCst);
        }
        Ok(true)
    }
}
struct Provider(Arc<Mutex<State>>);
impl ReleaseProviderPort for Provider {
    fn plan(&mut self, job: &Value, lease: RequireLease) -> Result<Value, ProviderError> {
        lease().map_err(ProviderError::Publication)?;
        let mut receipt = serde_json::Map::new();
        for key in IDENTITY {
            receipt.insert(key.into(), job[key].clone());
        }
        Ok(
            json!({"status":"pending","receipt":receipt,"summary":"New eligible release observed; no activation in fixture."}),
        )
    }
    fn reconcile(
        &mut self,
        _: &Value,
        _: Option<&Value>,
        lease: RequireLease,
    ) -> Result<Value, ProviderError> {
        lease().map_err(ProviderError::Publication)?;
        let mut s = self.0.lock().unwrap();
        if s.fail_lease_after_actor {
            s.renew = false;
        }
        if s.stop_after_actor {
            s.stop.store(true, Ordering::SeqCst);
        }
        Err(ProviderError::Publication(PublicationError::new(
            "historical_rollback_pending",
        )))
    }
    fn activate(&mut self, _: &Value, _: &Value, _: RequireLease) -> Result<Value, ProviderError> {
        panic!("no activation")
    }
    fn rollback(&mut self, _: &Value, _: &Value, _: RequireLease) -> Result<Value, ProviderError> {
        panic!("no rollback mutation")
    }
}
fn config() -> PublicationConfig {
    let worker=crate::worker::config::parse_config(&json!({
        "worker_id":"fixture-worker","owner":"fixture-owner",
        "database":{"host":"/run/postgresql","port":5432,"name":"forge_agent","user":"fixture"},
        "account":{"user":"fixture","uid":1000,"gid":1000,"home":"/srv/home"},
        "workspace_root":"/srv/workspaces","state_root":"/srv/state","projects":{"homelab":"/srv/source"},
        "profiles":{"codex-primary":{"backend":"codex","model":"fixture","modes":["plan"]}},
        "binaries":{"codex":"/usr/bin/false"},"autonomous_projects":["homelab"]
    })).unwrap();
    let branch =
        crate::publication::ci_contract::CiGateContractFactory::new("forge-sdlc-jenkins-v4")
            .unwrap()
            .create()
            .plan("detached")
            .unwrap();
    crate::publication::publication_config::parse_config(&json!({
        "worker_config":"/srv/worker.json","repositories":{"homelab":"fixture/project"},"github_config_dir":"/srv/home/.config/gh",
        "merge_enabled":true,"hosted_provider":"jenkins","jenkins_delivery_config":"/srv/branch.json",
        "post_merge_enabled":true,"post_merge_jenkins_delivery_config":"/srv/main.json","jenkins_verification_profile":"forge-sdlc-jenkins-v4",
        "jenkins_verification_scope":"branch","checks":branch.checks,"required_hosted_checks":branch.required_hosted_checks(),
        "delivery_enabled":true,"release_enabled":true,"release_actor_sha256":"e".repeat(64)
    }),&worker,None).unwrap()
}
fn job(historical: bool) -> Value {
    let mut job = json!({
        "release_id":Uuid::new_v4().to_string(),"verification_id":Uuid::new_v4().to_string(),"ci_action_id":Uuid::new_v4().to_string(),
        "owner_id":"fixture-owner","project_alias":"homelab","commit_sha":"a".repeat(40),"tree_sha":"b".repeat(40),
        "ci_receipt_sha256":"c".repeat(64),"gate_manifest_sha256":"d".repeat(64),"lease_token":Uuid::new_v4().to_string(),"generation":1,"request":null
    });
    if historical {
        let mut plan = serde_json::Map::new();
        for key in IDENTITY {
            plan.insert(key.into(), job[key].clone());
        }
        plan.insert("version".into(), json!(1));
        plan.insert("policy".into(), json!("forge-portal-web-only-v1"));
        plan.insert("artifact_manifest_sha256".into(), json!("e".repeat(64)));
        let digest = crate::canonical::sha256_hex(
            crate::canonical::canonical_json(&Value::Object(plan.clone())).as_bytes(),
        );
        plan.insert("plan_sha256".into(), json!(digest));
        job["request"] = Value::Object(plan);
    }
    job
}
fn worker(jobs: Vec<Value>, persistence: Persistence) -> (ReleaseWorker, Arc<Mutex<State>>) {
    let state = Arc::new(Mutex::new(State {
        queue: jobs.into(),
        active: None,
        claimed: vec![],
        finishes: vec![],
        start_admissions: VecDeque::new(),
        checkpoint_allowed: None,
        checkpoints: vec![],
        renew: true,
        persistence,
        fail_lease_after_actor: false,
        stop_after_actor: false,
        stop: Arc::new(AtomicBool::new(false)),
    }));
    let mut worker = ReleaseWorker::new(
        config(),
        Arc::new(Store(state.clone())),
        Box::new(Provider(state.clone())),
    )
    .unwrap();
    worker.stop = state.lock().unwrap().stop.clone();
    (worker, state)
}
fn assert_original(error: ProviderError) {
    assert!(
        matches!(error,ProviderError::Publication(PublicationError::Code(code))if code=="historical_rollback_pending")
    );
}
#[test]
fn acknowledged_old_pending_closes_turn_and_claims_new_release() {
    let old = job(true);
    let new = job(false);
    let (mut worker, state) = worker(vec![old.clone(), new.clone()], Persistence::Ack);
    assert!(worker.run_batch().unwrap());
    let s = state.lock().unwrap();
    assert_eq!(
        s.claimed,
        vec![
            old["release_id"].as_str().unwrap(),
            new["release_id"].as_str().unwrap()
        ]
    );
    assert!(s.active.is_none());
    assert_eq!(s.finishes.len(), 2);
    let (_, status, receipt, summary) = &s.finishes[0];
    assert_eq!(status, "pending");
    assert_eq!(
        summary,
        "Portal release reconciliation pending: historical_rollback_pending."
    );
    assert_eq!(receipt["reconciliation_required"], true);
    for key in PLAN_KEYS {
        assert_eq!(receipt[key], old["request"][key]);
    }
    assert!(s
        .finishes
        .iter()
        .all(|(_, status, _, _)| status == "pending"));
}
#[test]
fn refused_or_failed_pending_persistence_preserves_actor_error_and_lease() {
    for persistence in [Persistence::Refused, Persistence::Error] {
        let (mut worker, state) = worker(vec![job(true), job(false)], persistence);
        assert_original(worker.run_batch().unwrap_err());
        let s = state.lock().unwrap();
        assert_eq!(s.claimed.len(), 1);
        assert!(s.active.is_some());
        assert!(s.finishes.is_empty());
        assert_eq!(s.queue.len(), 1);
    }
}
#[test]
fn lost_lease_or_stop_keeps_original_error_and_skips_pending_finish() {
    for cancel in [false, true] {
        let (mut worker, state) = worker(vec![job(true), job(false)], Persistence::Ack);
        {
            let mut s = state.lock().unwrap();
            s.fail_lease_after_actor = !cancel;
            s.stop_after_actor = cancel;
        }
        assert_original(worker.run_batch().unwrap_err());
        let s = state.lock().unwrap();
        assert_eq!(s.claimed.len(), 1);
        assert!(s.finishes.is_empty());
        assert_eq!(s.queue.len(), 1);
    }
}
#[test]
fn stop_during_acknowledgement_does_not_open_another_turn() {
    let (mut worker, state) = worker(vec![job(true), job(false)], Persistence::AckThenStop);
    assert_original(worker.run_batch().unwrap_err());
    let s = state.lock().unwrap();
    assert_eq!(s.claimed.len(), 1);
    assert_eq!(s.finishes.len(), 1);
    assert_eq!(s.finishes[0].1, "pending");
    assert_eq!(s.queue.len(), 1);
}
#[test]
fn acknowledged_pending_actor_failures_still_obey_eight_turn_bound() {
    let (mut worker, state) = worker((0..9).map(|_| job(true)).collect(), Persistence::Ack);
    assert!(worker.run_batch().unwrap());
    let s = state.lock().unwrap();
    assert_eq!(s.claimed.len(), 8);
    assert_eq!(s.finishes.len(), 8);
    assert_eq!(s.queue.len(), 1);
    assert!(s.active.is_none());
    assert!(s
        .finishes
        .iter()
        .all(|(_, status, _, _)| status == "pending"));
}
