//! Owned in-memory post-merge fixtures. No Jenkins/DB/files/processes are invoked;
//! synthetic receipts are never deployment qualification evidence.
use forge_core::provider::Factory;
use forge_work::publication::{
    ci_contract::CiGateContractFactory,
    delivery_stores::{PostMergeStorePort, RequireLease},
    post_merge::{PostMergeProviderPort, PostMergeWorker},
    publication_clients::ProviderError,
    publication_config::PublicationConfig,
};
use serde_json::{json, Value};
use std::{
    collections::VecDeque,
    convert::Infallible,
    sync::{Arc, Mutex},
};
use uuid::Uuid;

#[path = "post_merge_receipt.rs"]
mod receipt;
pub use receipt::{job, passed, request};
pub fn config_for(owner: &str) -> PublicationConfig {
    let worker = forge_work::worker::config::parse_config(&json!({
        "worker_id": "fixture-worker",
        "owner": owner,
        "database": {
            "host": "/run/postgresql",
            "port": 5432,
            "name": "forge_agent",
            "user": "fixture",
        },
        "account": {
            "user": "fixture",
            "uid": 1000,
            "gid": 1000,
            "home": "/srv/home",
        },
        "workspace_root": "/srv/workspaces",
        "state_root": "/srv/state",
        "projects": { "homelab": "/srv/source" },
        "profiles": {
            "codex-primary": {
                "backend": "codex",
                "model": "fixture",
                "modes": ["plan"],
            },
        },
        "binaries": { "codex": "/usr/bin/false" },
        "autonomous_projects": ["homelab"],
    }))
    .unwrap();
    let branch = CiGateContractFactory::new("forge-sdlc-jenkins-v4")
        .unwrap()
        .create()
        .plan("detached")
        .unwrap();
    forge_work::publication::publication_config::parse_config(
        &json!({
            "worker_config": "/srv/worker.json",
            "repositories": { "homelab": "fixture/project" },
            "github_config_dir": "/srv/home/.config/gh",
            "merge_enabled": true,
            "hosted_provider": "jenkins",
            "jenkins_delivery_config": "/srv/branch.json",
            "post_merge_enabled": true,
            "post_merge_jenkins_delivery_config": "/srv/main.json",
            "jenkins_verification_profile": "forge-sdlc-jenkins-v4",
            "jenkins_verification_scope": "branch",
            "checks": branch.checks,
            "required_hosted_checks": branch.required_hosted_checks(),
        }),
        &worker,
        None,
    )
    .unwrap()
}
#[derive(Default)]
pub struct State {
    pub job: Value,
    pub checkpoints: Vec<Value>,
    pub finishes: Vec<(String, Value)>,
    pub effects: Vec<(String, Value)>,
    pub lease: bool,
    pub checkpoint_allowed: bool,
    pub active: bool,
}
pub struct Store(pub Arc<Mutex<State>>);
impl PostMergeStorePort for Store {
    fn post_merge_claim(&self, _: &str) -> Result<Option<Value>, ProviderError> {
        let s = self.0.lock().unwrap();
        Ok(s.active.then(|| s.job.clone()))
    }
    fn post_merge_renew(&self, _: &Value) -> Result<bool, ProviderError> {
        Ok(self.0.lock().unwrap().lease)
    }
    fn post_merge_start_allowed(&self, _: &Value) -> Result<bool, ProviderError> {
        Ok(true)
    }
    fn post_merge_checkpoint(&self, _: &Value, request: &Value) -> Result<bool, ProviderError> {
        let mut s = self.0.lock().unwrap();
        if !s.checkpoint_allowed {
            return Ok(false);
        }
        s.job["request"] = request.clone();
        s.checkpoints.push(request.clone());
        Ok(true)
    }
    fn post_merge_retry(&self, job: &Value, cleanup: &Value) -> Result<bool, ProviderError> {
        let mut s = self.0.lock().unwrap();
        assert_eq!(job["post_merge_id"], s.job["post_merge_id"]);
        assert!(forge_work::publication::post_merge::stopped_receipt(
            &s.job["request"],
            cleanup
        ));
        s.job["verification_attempt_id"] = json!(Uuid::from_u128(6).to_string());
        s.job["request"] = Value::Null;
        s.job["receipt"] = Value::Null;
        s.active = true;
        Ok(true)
    }
    fn post_merge_finish(
        &self,
        _: &Value,
        status: &str,
        receipt: &Value,
        _: &str,
    ) -> Result<bool, ProviderError> {
        let mut s = self.0.lock().unwrap();
        s.job["receipt"] = receipt.clone();
        s.finishes.push((status.into(), receipt.clone()));
        s.active = status == "pending";
        Ok(true)
    }
}
#[derive(Clone, Copy)]
pub enum Reply {
    Pending,
    Passed,
    WrongTree,
    MissingPhases,
    Cancelled,
    ForeignCancellation,
}
pub struct Provider {
    state: Arc<Mutex<State>>,
    script: VecDeque<Reply>,
}
pub struct ProviderFactory {
    state: Arc<Mutex<State>>,
    script: Vec<Reply>,
}
impl ProviderFactory {
    pub fn new(state: Arc<Mutex<State>>, script: Vec<Reply>) -> Self {
        Self { state, script }
    }
}
impl Factory<Provider> for ProviderFactory {
    type Error = Infallible;
    fn create(&self) -> Result<Provider, Infallible> {
        Ok(Provider {
            state: self.state.clone(),
            script: self.script.iter().copied().collect(),
        })
    }
}
impl Provider {
    fn observe(
        &mut self,
        kind: &str,
        request: &Value,
        lease: RequireLease,
    ) -> Result<Value, ProviderError> {
        lease()?;
        self.state
            .lock()
            .unwrap()
            .effects
            .push((kind.into(), request.clone()));
        let reply = self.script.pop_front().expect("unexpected provider effect");
        let (status, receipt) = match reply {
            Reply::Pending => (
                "pending",
                json!({
                    "provider": "jenkins",
                    "process_started": false,
                    "queue_id": 7,
                }),
            ),
            Reply::Passed => ("passed", passed(request)),
            Reply::MissingPhases => {
                let mut r = passed(request);
                r.as_object_mut().unwrap().remove("phase_results");
                ("passed", r)
            }
            Reply::WrongTree => {
                let mut r = passed(request);
                r["candidate_tree"] = json!(if request["candidate_tree"] == "d".repeat(40) {
                    "a"
                } else {
                    "d"
                }
                .repeat(40));
                ("passed", r)
            }
            Reply::Cancelled => (
                "cancelled",
                json!({
                    "provider": "jenkins",
                    "target_action_id": request["action_id"],
                    "process_started": false,
                }),
            ),
            Reply::ForeignCancellation => (
                "cancelled",
                json!({
                    "provider": "jenkins",
                    "target_action_id": Uuid::from_u128(99).to_string(),
                    "process_started": false,
                }),
            ),
        };
        Ok(json!({
            "status": status,
            "receipt": receipt,
            "summary": "Owned post-merge fixture",
        }))
    }
}
impl PostMergeProviderPort for Provider {
    fn prepare(&mut self, job: &Value, lease: RequireLease) -> Result<Value, ProviderError> {
        lease()?;
        self.state
            .lock()
            .unwrap()
            .effects
            .push(("prepare".into(), job.clone()));
        Ok(json!({"status":"prepared","request":request(job)}))
    }
    fn verify(
        &mut self,
        _: &Value,
        request: &Value,
        lease: RequireLease,
    ) -> Result<Value, ProviderError> {
        self.observe("verify", request, lease)
    }
    fn cancel(
        &mut self,
        _: &Value,
        request: &Value,
        lease: RequireLease,
    ) -> Result<Value, ProviderError> {
        self.observe("cancel", request, lease)
    }
}
pub struct World {
    pub state: Arc<Mutex<State>>,
    pub worker: PostMergeWorker,
}
impl World {
    pub fn new(script: Vec<Reply>) -> Self {
        let state = Arc::new(Mutex::new(State {
            job: job(),
            lease: true,
            checkpoint_allowed: true,
            active: true,
            ..State::default()
        }));
        let factory = ProviderFactory::new(state.clone(), script);
        let provider = factory.create().unwrap();
        assert!(
            state.lock().unwrap().effects.is_empty(),
            "construction must be effect-free"
        );
        let worker = PostMergeWorker::new(
            config_for("fixture-owner"),
            Arc::new(Store(state.clone())),
            Box::new(provider),
        )
        .unwrap();
        assert!(
            state.lock().unwrap().effects.is_empty(),
            "worker construction must be effect-free"
        );
        Self { state, worker }
    }
    pub fn turn(&mut self) -> Result<bool, ProviderError> {
        self.worker.run_once()
    }
    pub fn status(&self) -> String {
        self.state
            .lock()
            .unwrap()
            .finishes
            .last()
            .unwrap()
            .0
            .clone()
    }
    pub fn counts(&self) -> EffectCounts {
        let s = self.state.lock().unwrap();
        let count = |kind| s.effects.iter().filter(|(k, _)| k == kind).count();
        EffectCounts {
            prepare: count("prepare"),
            verify: count("verify"),
            cancel: count("cancel"),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct EffectCounts {
    pub prepare: usize,
    pub verify: usize,
    pub cancel: usize,
}
