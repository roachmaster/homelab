use super::fake_tx::*;
use super::*;

fn pin_world() -> PinWorld {
    let workflow_id = Uuid::from_u128(101);
    let task_id = Uuid::from_u128(102);
    let attempt_id = Uuid::from_u128(103);
    let receipt_id = Uuid::from_u128(104);
    let snapshot = snapshot();
    let recipe = PinnedRecipe::from_snapshot(&snapshot, "author_plan", &native).unwrap();
    let records = Rc::new(RefCell::new(PinRecords::default()));
    let template = FakeTx {
        scope: 7,
        lease: None,
        state: None,
        task: Some(json!({
            "id": task_id.to_string(),
            "workflow_id": workflow_id.to_string(),
            "project_alias": "homelab",
            "mode": "plan",
            "status": "failed",
            "revision": 3,
            "latest_attempt_id": attempt_id.to_string(),
            "agent_profile": "agy-author",
            "pinned_recipe": recipe.to_dict(),
            "recipe_digest": recipe.digest,
            "created_at": "2026-11-27T00:00:00+00:00",
            "workflow_required": true,
        })),
        workflow: Some(json!({
            "workflow_id": workflow_id.to_string(),
            "owner_id": "owner",
            "project_alias": "homelab",
            "root_task_id": task_id.to_string(),
            "phase": "plan",
            "enabled": true,
            "plan_revisions": 0,
            "policy_digest": snapshot["policy_digest"],
            "snapshot": snapshot,
        })),
        previous_action: None,
        attempt: Some(json!({
            "phase": "stopped",
            "outcome": "failed",
            "summary": BINARY_PIN_FAILURE,
            "reservation_active": false,
            "started_at": "2026-11-27T00:30:00+00:00",
            "finished_at": "2026-11-27T01:00:00+00:00",
            "published_at": "2026-11-27T01:00:00+00:00",
            "unit_name": "forge-attempt-pin.service",
            "pinned_recipe": recipe.to_dict(),
            "recipe_digest": recipe.digest,
            "agent_profile": "agy-author",
        })),
        receipt: Some(json!({
            "attempt_id": attempt_id.to_string(),
            "task_revision": 3,
            "stop_proof": {
                "scope_stopped": true,
                "source": "systemd",
                "unit_name": "forge-attempt-pin.service",
                "checked_at": "2026-11-27T01:05:00+00:00",
            },
        })),
        busy: false,
        prefix_actions: Vec::new(),
        newer_plan: false,
        task_blocked: false,
        cancel_event: false,
        busy_any: false,
        route_actions: Vec::new(),
        successful_attempt: None,
        resume_used: 0,
        review_open: false,
        worker_rows: vec![ready_row("agy-author", "plan")],
        readiness_rows: vec![ready_row("codex-reviewer", "review")],
        records: records.clone(),
    };
    let command = BinaryPinRecovery {
        project_alias: "homelab".to_string(),
        task_id,
        attempt_id,
        expected_revision: 3,
        reconciliation_receipt_id: receipt_id,
        idempotency_key: "pin-key-1".to_string(),
        note: "verified on the host".to_string(),
    };
    let proof = PinProof {
        evidence: BinaryPinEvidence {
            task_id,
            attempt_id,
            source_revision: 3,
            reconciliation_receipt_id: receipt_id,
            recipe_digest: recipe.digest.clone(),
            binary_path: "/usr/local/bin/antigravity".to_string(),
            binary_sha256: "c".repeat(64),
            binary_version: "1.5.12".to_string(),
            source_config_sha256: "d".repeat(64),
            manifest_sha256: "e".repeat(64),
            worker_id: "worker-1".to_string(),
            incarnation: Uuid::from_u128(200),
            activated_at: "2026-11-27T02:00:00+00:00".to_string(),
        },
    };
    PinWorld {
        template,
        records,
        command,
        proof,
        decisions_receipt: json!({"status": "resumed", "task_id": task_id.to_string()}),
    }
}

#[test]
fn binary_pin_recovery_resumes_and_records() {
    let world = pin_world();
    let store = world.store();
    let receipt = store
        .recover_binary_pin(&world.command, &world.proof)
        .expect("recovery");
    assert_eq!(receipt, world.decisions_receipt);
    let records = world.records.borrow();
    assert_eq!(
        records.workflow_updates,
        vec![json!({"enabled": true, "phase": "plan", "escalation_reason": ""})]
    );
    assert_eq!(records.actions.len(), 1);
    let action = &records.actions[0];
    assert_eq!(action["kind"], json!("decide"));
    assert_eq!(action["intent"]["policy"], json!(BINARY_PIN_POLICY));
    assert_eq!(
        action["finish_receipt"]["status"],
        json!("stopped_binary_pin_recovered")
    );
    assert_eq!(records.events.len(), 1);
    assert_eq!(records.events[0]["kind"], json!("checkpoint"));
    assert_eq!(
        records.events[0]["payload"]["stage"],
        json!("stopped_binary_pin_recovery")
    );
}

#[test]
fn binary_pin_replay_returns_the_stored_receipt() {
    let mut world = pin_world();
    let request = json!({
        "project_alias": "homelab",
        "task_id": world.command.task_id.to_string(),
        "attempt_id": world.command.attempt_id.to_string(),
        "expected_revision": 3,
        "reconciliation_receipt_id":
            world.command.reconciliation_receipt_id.to_string(),
        "idempotency_key": "pin-key-1",
        "note": "verified on the host",
    });
    let intent = json!({"policy": BINARY_PIN_POLICY, "request": request});
    world.template.previous_action = Some(json!({
        "status": "completed",
        "intent": intent,
        "finish_receipt": {
            "status": "stopped_binary_pin_recovered",
            "intent_sha256": sha256_canonical(&intent),
            "receipt": {"status": "already_recovered"},
        },
    }));
    let store = world.store();
    let receipt = store
        .recover_binary_pin(&world.command, &world.proof)
        .expect("replay");
    assert_eq!(receipt, json!({"status": "already_recovered"}));
    assert!(world.records.borrow().actions.is_empty());
}

#[test]
fn binary_pin_replay_with_a_different_request_conflicts() {
    let mut world = pin_world();
    let mut request = json!({
        "project_alias": "homelab",
        "task_id": world.command.task_id.to_string(),
        "attempt_id": world.command.attempt_id.to_string(),
        "expected_revision": 3,
        "reconciliation_receipt_id":
            world.command.reconciliation_receipt_id.to_string(),
        "idempotency_key": "pin-key-1",
        "note": "verified on the host",
    });
    request["note"] = json!("a different note");
    let intent = json!({"policy": BINARY_PIN_POLICY, "request": request});
    world.template.previous_action = Some(json!({
        "status": "completed",
        "intent": intent,
        "finish_receipt": {
            "status": "stopped_binary_pin_recovered",
            "intent_sha256": sha256_canonical(&intent),
            "receipt": {"status": "already_recovered"},
        },
    }));
    let store = world.store();
    assert_eq!(
        store.recover_binary_pin(&world.command, &world.proof),
        Err(idempotency_conflict())
    );
}

#[test]
fn binary_pin_refuses_a_task_that_is_not_failed() {
    let mut world = pin_world();
    world.template.task.as_mut().unwrap()["status"] = json!("running");
    let store = world.store();
    assert_eq!(
        store.recover_binary_pin(&world.command, &world.proof),
        Err(not_reviewable())
    );
}

#[test]
fn binary_pin_requires_reconcile_when_the_attempt_differs() {
    let mut world = pin_world();
    world.template.attempt.as_mut().unwrap()["summary"] = json!("some other failure");
    let store = world.store();
    assert_eq!(
        store.recover_binary_pin(&world.command, &world.proof),
        Err(reconcile_required())
    );
}

#[test]
fn binary_pin_refuses_while_the_workflow_is_busy() {
    let mut world = pin_world();
    world.template.busy = true;
    let store = world.store();
    assert_eq!(
        store.recover_binary_pin(&world.command, &world.proof),
        Err(not_reviewable())
    );
}

#[test]
fn binary_pin_rejects_evidence_activated_before_the_attempt_finished() {
    let mut world = pin_world();
    world.proof.evidence.activated_at = "2026-11-27T00:45:00+00:00".to_string();
    let store = world.store();
    assert_eq!(
        store.recover_binary_pin(&world.command, &world.proof),
        Err(mismatch())
    );
}

// -- Model-route recovery over the same harness -----------------

struct RouteProof {
    evidence: ModelRouteEvidence,
}

impl QuotaProofPort for RouteProof {
    fn acquire(
        &self,
        _command: &ModelRoute,
        _task: &Value,
        _attempt: &Value,
        _workflow: &Value,
        _catalog: &dyn WorkflowCatalog,
    ) -> Result<ModelRouteEvidence, WorkError> {
        Ok(self.evidence.clone())
    }
}

struct RouteWorld {
    pin: PinWorld,
    command: ModelRoute,
    proof: RouteProof,
}

fn route_world() -> RouteWorld {
    let mut pin = pin_world();
    {
        let task = pin.template.task.as_mut().unwrap();
        task["status"] = json!("quota_blocked");
        task["root_task_id"] = json!(pin.command.task_id.to_string());
        let attempt = pin.template.attempt.as_mut().unwrap();
        attempt["outcome"] = json!("quota_blocked");
        attempt["summary"] = json!(QUOTA_SUMMARY);
        pin.template.readiness_rows = vec![
            ready_row_m("agy-author", "gemini-backup", "plan"),
            ready_row_m("agy-author", "gemini-backup", "implement"),
            ready_row("codex-reviewer", "review"),
        ];
    }
    let snapshot = snapshot();
    let recipe = PinnedRecipe::from_snapshot(&snapshot, "author_plan", &native).unwrap();
    let command = ModelRoute::new(
        "homelab",
        pin.command.task_id,
        pin.command.attempt_id,
        3,
        pin.command.reconciliation_receipt_id,
        "gemini-backup",
        "route-key-1",
        "quota hit",
    )
    .unwrap();
    let proof = RouteProof {
        evidence: ModelRouteEvidence {
            task_id: pin.command.task_id,
            attempt_id: pin.command.attempt_id,
            source_revision: 3,
            recipe_digest: recipe.digest.clone(),
            model: "gemini-backup".to_string(),
            source_config_sha256: "f".repeat(64),
            error_sha256: "aeb6f801f8121cdd783d2841b96c3610c227d73b066c2c0c1ed45b9230c4ee80"
                .to_string(),
            audit_sha256: "9".repeat(64),
        },
    };
    RouteWorld {
        pin,
        command,
        proof,
    }
}

#[test]
fn model_route_recovery_resumes_on_the_backup_and_records() {
    let world = route_world();
    let store = world.pin.store();
    let receipt = store
        .recover_model_route(&world.command, &world.proof)
        .expect("recovery");
    assert_eq!(receipt, world.pin.decisions_receipt);
    let records = world.pin.records.borrow();
    assert_eq!(
        records.workflow_updates,
        vec![json!({"enabled": true, "phase": "plan", "escalation_reason": ""})]
    );
    assert_eq!(records.actions.len(), 1);
    let action = &records.actions[0];
    assert_eq!(action["intent"]["policy"], json!(MODEL_ROUTE_POLICY));
    assert_eq!(action["intent"]["model"], json!("gemini-backup"));
    assert_eq!(
        action["finish_receipt"]["status"],
        json!("provider_model_routed")
    );
    assert_eq!(records.events.len(), 1);
    assert_eq!(
        records.events[0]["payload"]["stage"],
        json!("provider_model_route")
    );
    assert_eq!(
        records.events[0]["payload"]["model"],
        json!("gemini-backup")
    );
}

#[test]
fn model_route_replay_returns_the_stored_receipt() {
    let mut world = route_world();
    let request = json!({
        "project_alias": "homelab",
        "task_id": world.command.task_id.to_string(),
        "attempt_id": world.command.attempt_id.to_string(),
        "expected_revision": 3,
        "reconciliation_receipt_id":
            world.command.reconciliation_receipt_id.to_string(),
        "model": "gemini-backup",
        "idempotency_key": "route-key-1",
        "note": "quota hit",
    });
    world.pin.template.previous_action = Some(json!({
        "intent": {"request": request},
        "finish_receipt": {"receipt": {"status": "already_routed"}},
    }));
    let store = world.pin.store();
    let receipt = store
        .recover_model_route(&world.command, &world.proof)
        .expect("replay");
    assert_eq!(receipt, json!({"status": "already_routed"}));
    assert!(world.pin.records.borrow().actions.is_empty());
}

#[test]
fn model_route_refuses_a_second_route() {
    let mut world = route_world();
    world.pin.template.prefix_actions = vec![json!({"kind": "decide"})];
    let store = world.pin.store();
    assert_eq!(
        store.recover_model_route(&world.command, &world.proof),
        Err(not_reviewable())
    );
}

#[test]
fn model_route_refuses_a_blocked_workflow() {
    let mut world = route_world();
    world.pin.template.task_blocked = true;
    let store = world.pin.store();
    assert_eq!(
        store.recover_model_route(&world.command, &world.proof),
        Err(not_reviewable())
    );
}

#[test]
fn model_route_demands_reconcile_while_busy() {
    let mut world = route_world();
    world.pin.template.busy_any = true;
    let store = world.pin.store();
    assert_eq!(
        store.recover_model_route(&world.command, &world.proof),
        Err(reconcile_required())
    );
}

#[test]
fn model_route_rejects_evidence_for_another_model() {
    let mut world = route_world();
    world.proof.evidence.model = "gemini-primary".to_string();
    let store = world.pin.store();
    assert_eq!(
        store.recover_model_route(&world.command, &world.proof),
        Err(mismatch())
    );
}

// -- Quota wait/resume over the same harness --------------------

struct WaitWorld {
    pin: PinWorld,
    command: ModelRoute,
}

fn wait_world(summary: &str) -> WaitWorld {
    let mut pin = pin_world();
    {
        let task = pin.template.task.as_mut().unwrap();
        task["status"] = json!("quota_blocked");
        task["root_task_id"] = json!(pin.command.task_id.to_string());
        let attempt = pin.template.attempt.as_mut().unwrap();
        attempt["outcome"] = json!("quota_blocked");
        attempt["summary"] = json!(summary);
        pin.template.readiness_rows = vec![ready_row("agy-author", "plan")];
    }
    let command = ModelRoute::new(
        "homelab",
        pin.command.task_id,
        pin.command.attempt_id,
        3,
        pin.command.reconciliation_receipt_id,
        "gemini-primary",
        "wait-key-1",
        "quota hit",
    )
    .unwrap();
    WaitWorld { pin, command }
}

const RESET_SOON: &str = "Provider quota exhausted; waiting for allowance. [forge-provider-quota-v1 reset=60 error=aeb6f801f8121cdd783d2841b96c3610c227d73b066c2c0c1ed45b9230c4ee80]";

#[test]
fn quota_wait_without_a_reset_records_the_wait_only() {
    let world = wait_world(QUOTA_SUMMARY);
    let store = world.pin.store();
    let result = store
        .wait_or_resume_model_route(&world.command, false, &NoAuthorHandoff)
        .expect("wait");
    assert_eq!(result, Value::Null);
    let records = world.pin.records.borrow();
    assert_eq!(records.actions.len(), 1);
    assert_eq!(
        records.actions[0]["source_key"],
        json!(format!("provider-quota-wait:{}", world.command.attempt_id))
    );
    assert_eq!(records.actions[0]["intent"]["ready_at"], Value::Null);
    assert_eq!(records.events.len(), 1);
    assert_eq!(
        records.events[0]["payload"]["stage"],
        json!("provider_quota_wait")
    );
}

#[test]
fn quota_resume_after_the_reset_resumes_and_records() {
    let world = wait_world(RESET_SOON);
    let store = world.pin.store();
    let result = store
        .wait_or_resume_model_route(&world.command, false, &NoAuthorHandoff)
        .expect("resume");
    assert_eq!(result, Value::Null);
    let records = world.pin.records.borrow();
    assert_eq!(records.actions.len(), 2);
    assert_eq!(
        records.actions[1]["source_key"],
        json!(format!(
            "provider-quota-resume:{}",
            world.command.attempt_id
        ))
    );
    assert_eq!(
        records.actions[1]["finish_receipt"]["status"],
        json!("provider_quota_resumed")
    );
    assert_eq!(
        records.actions[1]["finish_receipt"]["receipt"],
        world.pin.decisions_receipt
    );
    assert_eq!(
        records.actions[0]["intent"]["ready_at"],
        json!("2026-11-27T01:01:00+00:00")
    );
}

#[test]
fn quota_resume_stops_at_the_episode_limit() {
    let mut world = wait_world(RESET_SOON);
    world.pin.template.resume_used = 20;
    let store = world.pin.store();
    let result = store
        .wait_or_resume_model_route(&world.command, false, &NoAuthorHandoff)
        .expect("capped");
    assert_eq!(result, Value::Null);
    let records = world.pin.records.borrow();
    assert_eq!(records.actions.len(), 1);
    assert_eq!(
        records.actions[0]["intent"]["reset_resumes_used"],
        json!(20)
    );
}

#[test]
fn quota_resume_refuses_an_open_review() {
    let mut world = wait_world(RESET_SOON);
    world.pin.template.review_open = true;
    let store = world.pin.store();
    assert_eq!(
        store.wait_or_resume_model_route(&world.command, false, &NoAuthorHandoff),
        Err(not_reviewable())
    );
}

#[test]
fn quota_wait_requires_the_stopped_attempt_evidence() {
    let mut world = wait_world(RESET_SOON);
    world.pin.template.attempt = None;
    let store = world.pin.store();
    assert_eq!(
        store.wait_or_resume_model_route(&world.command, false, &NoAuthorHandoff),
        Err(reconcile_required())
    );
}
