//! Offline tests driving `ExternalWorkflowStore` (`external_workflow.rs`,
//! `external_overrides.rs`, `external_recovery.rs`, `external_step`) over
//! scripted `ExternalTx`, `ExternalGrantProvider`, and `ExternalVerificationPort`.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::Arc;

use serde_json::{json, Value};
use uuid::Uuid;

use crate::canonical::{canonical_json, sha256_hex};
use crate::external_grants::{EvidenceLock, ExternalGrantProvider};
use crate::external_step::{validate_gate_reference, ExternalVerificationPort};
use crate::external_tx::{ExternalTx, ExternalTxFactory, LockMode};
use crate::external_workflow::{ExternalProfileInfo, ExternalWorkflowStore};
use crate::flow_config::{
    ExternalWorkflowPolicy, NativePolicyRef, RecipeCatalog, ResolvedRecipe,
    EXTERNAL_AUTONOMY_VERSION,
};
use crate::operator_dtos::ExternalRetryPolicyContinuation;
use crate::pinned_recipe::external_policy;
use crate::retry_events::{RetryEvents, RetryScope};
use crate::work_actors::Actor;
use crate::work_error::WorkError;
use crate::workflow::NATIVE_POLICY_DIGESTS;

#[derive(Default)]
pub(crate) struct ExtLog {
    pub events: Vec<Value>,
    pub contexts: Vec<(Uuid, String)>,
    pub workflow_tasks: Vec<(Uuid, String)>,
    pub workflow_state_updates: Vec<Value>,
    pub task_updates: Vec<(Uuid, Value)>,
    pub reviews_updated: Vec<(Uuid, Value)>,
    pub actions_inserted: Vec<Value>,
    pub cancels: Vec<Value>,
}

#[derive(Clone, Default)]
pub(crate) struct ScriptedExternalTx {
    pub owner: String,
    pub workflows: BTreeMap<Uuid, Value>,
    pub tasks: BTreeMap<Uuid, Value>,
    pub reviews: BTreeMap<Uuid, Value>,
    pub actions_by_key: BTreeMap<(String, String), Value>,
    pub discover_rows: Vec<Value>,
    pub leased_rows: Vec<Value>,
    pub control_receipts: BTreeMap<String, Value>,
    pub artifact: Option<Value>,
    pub result_chunks: Vec<String>,
    pub attempt_unit: Option<String>,
    pub scope_ok: bool,
    pub any_active: bool,
    pub cancel_hit: bool,
    pub save_revision: i64,
    pub reconciliation: Option<Value>,
    pub native_attempt: Option<Value>,
    pub adopted_event: Option<Value>,
    pub retry_event: Option<Value>,
    pub log: Rc<RefCell<ExtLog>>,
}

macro_rules! unused {
    ($name:ident, $($t:ty),* => $r:ty) => {
        fn $name(&mut self, $(_: $t),*) -> $r { unimplemented!() }
    };
}

impl RetryEvents for ScriptedExternalTx {
    fn observe_failure(
        &mut self,
        _scope: &RetryScope,
        _category: &str,
        _key: &str,
        _digest: &str,
        _prior_keys: &[String],
        _phase: &str,
        _legacy_sources: &[String],
    ) -> Result<Value, WorkError> {
        Ok(json!({
            "event_id": Uuid::from_u128(0x3100).to_string(),
            "used": 1,
            "limit": 20,
            "status": "open",
        }))
    }
    fn reserve(&mut self, event_id: Uuid, _source_key: &str) -> Result<Value, WorkError> {
        Ok(json!({
            "event_id": event_id.to_string(),
            "used": 2,
            "limit": 20,
            "status": "open",
        }))
    }
    fn resolve_verified(
        &mut self,
        _scope: &RetryScope,
        _category: &str,
        _source_key: &str,
        _evidence_digest: &str,
        _expected_kind: Option<&str>,
    ) -> Result<Value, WorkError> {
        Ok(json!({
            "event_id": Uuid::from_u128(0x3101).to_string(),
            "used": 20,
            "limit": 20,
            "status": "resolved",
        }))
    }
    fn resolve_open_scope(&mut self, _scope: &RetryScope) -> Result<i64, WorkError> {
        Ok(0)
    }
    fn adopt_legacy(
        &mut self,
        event_id: Uuid,
        prior_used: i64,
        _source_key: &str,
        _digest: &str,
    ) -> Result<Value, WorkError> {
        Ok(self.adopted_event.clone().unwrap_or_else(|| {
            json!({
                "event_id": event_id.to_string(),
                "used": prior_used,
                "limit": 20,
                "status": "open",
            })
        }))
    }
    fn bind_review(
        &mut self,
        _event_id: Uuid,
        _review_id: Uuid,
        _source_key: &str,
    ) -> Result<(), WorkError> {
        Ok(())
    }
    fn get(&mut self, event_id: Uuid) -> Result<Value, WorkError> {
        Ok(self.retry_event.clone().unwrap_or_else(|| {
            json!({
                "event_id": event_id.to_string(),
                "used": 5,
                "limit": 20,
                "status": "open",
            })
        }))
    }
    unused!(project, &RetryScope => Result<Option<Value>, WorkError>);
}

impl ExternalTx for ScriptedExternalTx {
    fn owner(&self) -> &str {
        &self.owner
    }
    fn savepoint(&mut self, _name: &str) -> Result<(), WorkError> {
        Ok(())
    }
    fn rollback_to_savepoint(&mut self, _name: &str) -> Result<(), WorkError> {
        Ok(())
    }
    fn release_savepoint(&mut self, _name: &str) -> Result<(), WorkError> {
        Ok(())
    }
    fn notify_jobs(&mut self) -> Result<(), WorkError> {
        Ok(())
    }
    fn notify_delivery(&mut self) -> Result<(), WorkError> {
        Ok(())
    }
    fn clock_now(&mut self) -> Result<i128, WorkError> {
        Ok(1_700_000_000_000_000_000)
    }
    fn insert_event(
        &mut self,
        _project: &str,
        _task_id: Uuid,
        kind: &str,
        payload: Value,
        _actor: &Actor,
        _cause: Option<&str>,
        _cause_detail: Option<&str>,
        _first: bool,
    ) -> Result<(), WorkError> {
        self.log
            .borrow_mut()
            .events
            .push(json!({"kind": kind, "payload": payload}));
        Ok(())
    }
    fn lock_task_row(&mut self, _project: &str, task_id: Uuid) -> Result<bool, WorkError> {
        Ok(self.tasks.contains_key(&task_id))
    }
    fn scope_enabled(
        &mut self,
        _p: &str,
        _profile: &str,
        _active: bool,
    ) -> Result<bool, WorkError> {
        Ok(self.scope_ok)
    }
    fn enqueue(&mut self, _project: &str, _task_id: Uuid) -> Result<Uuid, WorkError> {
        Ok(Uuid::from_u128(0x4100))
    }
    fn catalogue(&mut self) -> Result<Value, WorkError> {
        Ok(json!({}))
    }
    fn reconcile_external(&mut self) -> Result<(), WorkError> {
        Ok(())
    }
    fn artifact_by_task(&mut self, _p: &str, _t: Uuid) -> Result<Option<Value>, WorkError> {
        Ok(self.artifact.clone())
    }
    fn enqueue_v2(&mut self, _project: &str, _task_id: Uuid) -> Result<Uuid, WorkError> {
        Ok(Uuid::from_u128(0x4101))
    }
    fn insert_context(
        &mut self,
        assignment_id: Uuid,
        content: &str,
        _sha: &str,
    ) -> Result<(), WorkError> {
        self.log
            .borrow_mut()
            .contexts
            .push((assignment_id, content.to_string()));
        Ok(())
    }
    fn workflow_for_task(&mut self, _p: &str, _t: Uuid) -> Result<Option<Value>, WorkError> {
        Ok(self.workflows.values().next().cloned())
    }
    fn workflow_author_for_task(
        &mut self,
        _p: &str,
        _t: Uuid,
    ) -> Result<Option<String>, WorkError> {
        Ok(None)
    }
    fn workflow_by_identity(
        &mut self,
        _p: &str,
        workflow_id: Uuid,
        _root: Uuid,
        _for_update: bool,
    ) -> Result<Option<Value>, WorkError> {
        Ok(self.workflows.get(&workflow_id).cloned())
    }
    fn workflow_by_join(&mut self, _p: &str, _task_id: Uuid) -> Result<Option<Value>, WorkError> {
        Ok(self.workflows.values().next().cloned())
    }
    fn create_workflow(&mut self, row: &Value) -> Result<(Value, bool), WorkError> {
        let mut created = row.clone();
        let id = Uuid::from_u128(0x5001);
        created["workflow_id"] = json!(id.to_string());
        created["revision"] = json!(1);
        created["enabled"] = json!(true);
        created["plan_revisions"] = json!(0);
        created["code_revisions"] = json!(0);
        created["lease_until"] = Value::Null;
        self.workflows.insert(id, created.clone());
        Ok((created, true))
    }
    fn save_workflow(&mut self, w: &Value) -> Result<Option<i64>, WorkError> {
        self.save_revision += 1;
        let rev = int_or_default(w, "revision") + 1;
        Ok(Some(rev))
    }
    fn update_workflow_state(
        &mut self,
        _workflow_id: Uuid,
        state: &Value,
        _rev: Option<i64>,
    ) -> Result<u64, WorkError> {
        self.log
            .borrow_mut()
            .workflow_state_updates
            .push(state.clone());
        Ok(1)
    }
    fn insert_workflow_task(
        &mut self,
        _p: &str,
        task_id: Uuid,
        _wf: Uuid,
        role: &str,
    ) -> Result<(), WorkError> {
        self.log
            .borrow_mut()
            .workflow_tasks
            .push((task_id, role.to_string()));
        Ok(())
    }
    fn related_task(&mut self, _p: &str, _wf: Uuid, task_id: Uuid) -> Result<bool, WorkError> {
        Ok(self.tasks.contains_key(&task_id))
    }
    fn leased_workflows(&mut self, _projects: &[String]) -> Result<Vec<Value>, WorkError> {
        Ok(self.leased_rows.clone())
    }
    fn discover_tasks(&mut self, _p: &str, _author: &str) -> Result<Vec<Value>, WorkError> {
        Ok(self.discover_rows.clone())
    }
    fn task_row(
        &mut self,
        _p: &str,
        task_id: Uuid,
        _for_update: bool,
    ) -> Result<Option<Value>, WorkError> {
        Ok(self.tasks.get(&task_id).cloned())
    }
    fn update_task_row(&mut self, _p: &str, task_id: Uuid, set: &Value) -> Result<u64, WorkError> {
        self.log
            .borrow_mut()
            .task_updates
            .push((task_id, set.clone()));
        Ok(1)
    }
    fn insert_task_row(&mut self, _row: &Value) -> Result<(), WorkError> {
        Ok(())
    }
    fn workflow_tasks_locked(&mut self, _wf: Uuid) -> Result<Vec<Value>, WorkError> {
        Ok(self.tasks.values().cloned().collect())
    }
    fn task_attempt_active(&mut self, _task_id: Uuid) -> Result<bool, WorkError> {
        Ok(false)
    }
    fn attempts_active(&mut self, _wf: Uuid) -> Result<bool, WorkError> {
        Ok(self.any_active)
    }
    fn actions_active(&mut self, _wf: Uuid) -> Result<bool, WorkError> {
        Ok(self.any_active)
    }
    fn tasks_active(&mut self, _wf: Uuid) -> Result<bool, WorkError> {
        Ok(self.any_active)
    }
    fn any_active(&mut self, _wf: Uuid) -> Result<bool, WorkError> {
        Ok(self.any_active)
    }
    fn cancel_receipt_exists(&mut self, _task_ids: &[Uuid]) -> Result<bool, WorkError> {
        Ok(self.cancel_hit)
    }
    fn control_receipt(
        &mut self,
        _p: &str,
        _t: Uuid,
        key: &str,
    ) -> Result<Option<Value>, WorkError> {
        Ok(self.control_receipts.get(key).cloned())
    }
    fn insert_control_receipt(
        &mut self,
        _p: &str,
        _t: Uuid,
        action: &str,
        _key: &str,
        _dig: &str,
        _base: i64,
        _res: i64,
        receipt: &Value,
    ) -> Result<(), WorkError> {
        self.log
            .borrow_mut()
            .cancels
            .push(json!({"action": action, "receipt": receipt}));
        Ok(())
    }
    fn insert_review_row(&mut self, _row: &Value) -> Result<(), WorkError> {
        Ok(())
    }
    fn review_row(&mut self, review_id: Uuid, _lock: LockMode) -> Result<Option<Value>, WorkError> {
        Ok(self.reviews.get(&review_id).cloned())
    }
    fn update_review_row(&mut self, review_id: Uuid, set: &Value) -> Result<u64, WorkError> {
        self.log
            .borrow_mut()
            .reviews_updated
            .push((review_id, set.clone()));
        Ok(1)
    }
    fn reviewing_reviewer_task(&mut self, _wf: Uuid) -> Result<Option<Uuid>, WorkError> {
        Ok(None)
    }
    fn action_by_key(
        &mut self,
        _wf: Uuid,
        kind: &str,
        key: &str,
    ) -> Result<Option<Value>, WorkError> {
        Ok(self
            .actions_by_key
            .get(&(kind.to_string(), key.to_string()))
            .cloned())
    }
    fn expire_action(&mut self, _action_id: Uuid) -> Result<Option<Value>, WorkError> {
        Ok(None)
    }
    fn action_row(
        &mut self,
        _wf: Uuid,
        _action_id: Uuid,
        _share: bool,
    ) -> Result<Option<Value>, WorkError> {
        Ok(None)
    }
    fn insert_action_row(&mut self, row: &Value) -> Result<Value, WorkError> {
        self.log.borrow_mut().actions_inserted.push(row.clone());
        let mut inserted = row.clone();
        inserted["status"] = json!("queued");
        Ok(inserted)
    }
    fn verify_actions(&mut self, _wf: Uuid) -> Result<Vec<Value>, WorkError> {
        Ok(vec![])
    }
    fn fail_open_actions(&mut self, _wf: Uuid, _res: &Value) -> Result<u64, WorkError> {
        Ok(0)
    }
    fn native_attempt(
        &mut self,
        _p: &str,
        _t: Uuid,
        _a: Uuid,
        _r: i64,
    ) -> Result<Option<Value>, WorkError> {
        Ok(self.native_attempt.clone())
    }
    fn result_chunks(&mut self, _p: &str, _t: Uuid, _a: Uuid) -> Result<Vec<String>, WorkError> {
        Ok(self.result_chunks.clone())
    }
    fn failed_attempt(
        &mut self,
        _p: &str,
        _t: Uuid,
        _a: Uuid,
        _r: i64,
        _out: &str,
        _sum: &str,
    ) -> Result<Option<Value>, WorkError> {
        Ok(None)
    }
    fn reconciliation_by(
        &mut self,
        _p: &str,
        _t: Uuid,
        _a: Uuid,
        _rec: Uuid,
    ) -> Result<Option<Value>, WorkError> {
        Ok(self.reconciliation.clone())
    }
    fn attempt_unit_name(&mut self, _attempt_id: Uuid) -> Result<Option<String>, WorkError> {
        Ok(self.attempt_unit.clone())
    }
    fn existing_override(&mut self, _wf: Uuid) -> Result<Option<Value>, WorkError> {
        Ok(None)
    }
    fn insert_plan_override(&mut self, _row: &Value) -> Result<(), WorkError> {
        Ok(())
    }
}

fn int_or_default(v: &Value, k: &str) -> i64 {
    v.get(k).and_then(Value::as_i64).unwrap_or(1)
}

struct ExtTxFactory(ScriptedExternalTx);
impl ExternalTxFactory for ExtTxFactory {
    fn run(
        &self,
        _read_only: bool,
        body: &mut dyn FnMut(&mut dyn ExternalTx) -> Result<Value, WorkError>,
    ) -> Result<Value, WorkError> {
        let mut tx = self.0.clone();
        body(&mut tx)
    }
}

pub(crate) struct ExtCatalog;
impl RecipeCatalog for ExtCatalog {
    fn resolve(&self, profile: &str, mode: &str) -> Result<ResolvedRecipe, String> {
        if profile.starts_with("muse") {
            let (pd, _) = external_policy("forge-external-db-v2").unwrap();
            let doc = json!({
                "version": 2,
                "backend": "muse",
                "model": "external-runner",
                "resource_profile": "forge-external-db-v2",
                "mode": mode,
                "policy_digest": pd,
            });
            let digest = sha256_hex(canonical_json(&doc).as_bytes());
            Ok(ResolvedRecipe {
                resource_profile: "forge-external-db-v2".into(),
                policy_digest: pd,
                backend: "muse".into(),
                document: doc,
                digest,
            })
        } else {
            let doc = json!({
                "version": 2,
                "backend": "codex",
                "model": "gpt-5",
                "resource_profile": "forge-coding-v10",
                "mode": mode,
                "policy_digest": NATIVE_POLICY_DIGESTS[0],
            });
            let digest = sha256_hex(canonical_json(&doc).as_bytes());
            Ok(ResolvedRecipe {
                resource_profile: "forge-coding-v10".into(),
                policy_digest: NATIVE_POLICY_DIGESTS[0].into(),
                backend: "codex".into(),
                document: doc,
                digest,
            })
        }
    }
}

struct StubEvidenceLock {
    planning_event: Option<Value>,
}
impl EvidenceLock for StubEvidenceLock {
    fn lock_review_evidence(&mut self, _: Uuid, _: Uuid) -> Result<(), WorkError> {
        Ok(())
    }
    fn exhausted_reviewer_event(
        &mut self,
        _: Uuid,
        _: Uuid,
        _: Uuid,
        _: &str,
        _: &str,
    ) -> Result<Option<Value>, WorkError> {
        Ok(None)
    }
    fn exhausted_planning_event(&mut self, _: Uuid, _: &str) -> Result<Option<Value>, WorkError> {
        Ok(self.planning_event.clone())
    }
    fn has_planning_retry_event(&mut self) -> Result<bool, WorkError> {
        Ok(self.planning_event.is_some())
    }
}

pub(crate) struct StubGrantProvider {
    pub planning_event: Option<Value>,
}
impl ExternalGrantProvider for StubGrantProvider {
    fn acquire(
        &self,
        _: &str,
        _: &str,
        _: &str,
        _: Uuid,
    ) -> Result<Box<dyn EvidenceLock>, WorkError> {
        Ok(Box::new(StubEvidenceLock {
            planning_event: self.planning_event.clone(),
        }))
    }
}

struct StubVerifier;
impl ExternalVerificationPort for StubVerifier {
    fn verified_stage_observation(&self, _: &Value, _: &Value, _: &Value) -> Result<Value, String> {
        Ok(json!({"status": "passed", "checks_passed": true}))
    }
}

pub(crate) fn make_ext_store(
    tx: ScriptedExternalTx,
    grant: Option<Arc<dyn ExternalGrantProvider>>,
) -> ExternalWorkflowStore {
    let policy = ExternalWorkflowPolicy::new(
        "muse-author",
        "codex-reviewer",
        5,
        20,
        true,
        "merge",
        EXTERNAL_AUTONOMY_VERSION,
    )
    .unwrap();
    let policies = BTreeMap::from([("homelab".into(), policy)]);
    let profiles = BTreeMap::from([
        (
            "muse-author".into(),
            ExternalProfileInfo {
                execution_enabled: true,
                branch: Some("feature/muse".into()),
            },
        ),
        (
            "codex-reviewer".into(),
            ExternalProfileInfo {
                execution_enabled: true,
                branch: Some("feature/codex".into()),
            },
        ),
    ]);
    ExternalWorkflowStore::new(
        "forge-owner".into(),
        policies,
        Arc::new(ExtCatalog),
        NativePolicyRef {
            policy_id: "forge-coding-v10".into(),
            policy_digest: NATIVE_POLICY_DIGESTS[0].into(),
        },
        Arc::new(ExtTxFactory(tx)),
        profiles,
        "content-v2".into(),
        true,
        grant.clone(),
        grant,
        Some(Arc::new(StubVerifier)),
    )
}

#[test]
fn external_workflow_discover_step_cancel_and_validators_work_offline() {
    // Pure validators
    let hex_a = "a".repeat(40);
    let hex_b = "b".repeat(40);
    assert!(validate_gate_reference(&json!("a".repeat(64))).is_ok());
    assert!(validate_gate_reference(&json!("forge-sdlc-jenkins-v4:main")).is_ok());
    assert!(validate_gate_reference(&json!("bad")).is_err());

    let derived_scope =
        crate::branch_scope::derive_branch_scope(&hex_a, &hex_b, Some("feature/muse")).unwrap();
    let branch_cand = json!({
        "branch_scope": derived_scope,
        "candidate_commit": hex_a,
        "integration_base": hex_b,
        "source_branch": "feature/muse",
    });
    assert_eq!(
        ExternalWorkflowStore::validate_prepared_branch_scope(&branch_cand).unwrap(),
        derived_scope
    );
    let manifest_raw = canonical_json(&json!({
        "version": 1,
        "candidate_commit": hex_a,
        "candidate_tree": hex_b,
        "base_revision": hex_b,
        "summary": "implement change",
        "source_branch": "feature/muse",
    }));
    assert!(ExternalWorkflowStore::candidate_manifest(&manifest_raw).is_ok());

    // Discover + run_once + enqueue_ext + cancel
    let root_id = Uuid::from_u128(0x6001);
    let corr_id = Uuid::from_u128(0x6002);
    let root_task = json!({
        "id": root_id.to_string(),
        "correlation_id": corr_id.to_string(),
        "project_alias": "homelab",
        "agent_profile": "muse-author",
        "mode": "plan",
        "latest_attempt_id": null,
        "revision": 1,
        "prompt": "build x",
        "acceptance_criteria": "passes",
    });
    let mut tx = ScriptedExternalTx {
        owner: "forge-owner".into(),
        scope_ok: true,
        discover_rows: vec![root_task.clone()],
        ..Default::default()
    };
    tx.tasks.insert(root_id, root_task);

    let store = make_ext_store(tx.clone(), None);
    assert!(store.manages("homelab"));
    assert!(store.project_policy("homelab").is_some());
    assert!(store.run_once().unwrap());
    assert_eq!(tx.log.borrow().workflow_tasks.len(), 1);

    // Enqueue + cancel
    let policy = store.policies["homelab"].clone();
    let snap = policy
        .snapshot(
            &ExtCatalog,
            &NativePolicyRef {
                policy_id: "forge-coding-v10".into(),
                policy_digest: NATIVE_POLICY_DIGESTS[0].into(),
            },
        )
        .unwrap();
    let wf_id = Uuid::from_u128(0x6003);
    tx.workflows.insert(
        wf_id,
        json!({
            "workflow_id": wf_id.to_string(),
            "owner_id": "forge-owner",
            "project_alias": "homelab",
            "root_task_id": root_id.to_string(),
            "active_task_id": root_id.to_string(),
            "author_profile": "muse-author",
            "reviewer_profile": "codex-reviewer",
            "policy_digest": snap["policy_digest"],
            "snapshot": snap,
            "phase": "plan",
            "revision": 1,
            "state": {},
        }),
    );
    let store2 = make_ext_store(tx.clone(), None);
    let cancel_out = store2
        .cancel(
            "homelab",
            root_id,
            1,
            "cancel-key-1",
            None,
            Some("operator_request"),
        )
        .unwrap()
        .unwrap();
    assert_eq!(cancel_out["status"], "cancelled");

    // Continuation idempotency conflict check when grant is missing vs present
    let cmd = ExternalRetryPolicyContinuation {
        project_alias: "homelab".into(),
        workflow_id: wf_id,
        root_task_id: root_id,
        source_review_id: Uuid::from_u128(0x6005),
        expected_root_revision: 1,
        expected_workflow_revision: 1,
        idempotency_key: Uuid::from_u128(0x6004),
        reason: "continue".into(),
    };
    assert!(matches!(
        store2.continue_external_plan(&cmd),
        Err(WorkError::Rejected { status: 403, .. })
    ));

    // Replay continuation with grant provider
    let grant_store = make_ext_store(
        tx.clone(),
        Some(Arc::new(StubGrantProvider {
            planning_event: None,
        })),
    );
    // Workflow without matching review fails not_reviewable/not_found cleanly
    assert!(grant_store.continue_external_plan(&cmd).is_err());
}
