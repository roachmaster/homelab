use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use uuid::Uuid;

use crate::canonical::sha256_hex;
use crate::decision_requests::ReviewDecideRequest;
use crate::execution_policy::sha256_canonical;
use crate::peer_review::{parse_review_target, parse_review_verdict};
use crate::reviewer_correction::resume_intent_digest;
use crate::work_error::WorkError;
use crate::workflow::{bool_of, int_of, text, uuid_of, WorkflowStore};
use crate::workflow_ingress::parse_ts;
use crate::workflow_tx::WorkflowTx;

pub const OWNER_CODE_RESUME: &str = "forge-owner-code-resume-v1";
pub const OWNER_CODE_FOLLOWUP: &str = "forge-owner-code-resume-v2";
pub const OWNER_VERIFY_RETRY: &str = "forge-owner-verification-retry-v1";
pub const MAX_OWNER_SOURCE_ACTIONS: usize = 32;

pub fn owner_source_key(workflow_id: Uuid) -> String {
    format!("owner-code-resume:{workflow_id}")
}

pub fn followup_source_key(workflow_id: Uuid, peer_id: Uuid) -> String {
    format!("owner-code-resume-v2:{workflow_id}:{peer_id}")
}

pub fn verification_source_key(workflow_id: Uuid) -> String {
    format!("owner-verification-retry:{workflow_id}")
}

pub(super) fn not_reviewable() -> WorkError {
    WorkError::rejected(409, "not_reviewable")
}

pub(super) fn reconcile_required() -> WorkError {
    WorkError::rejected(409, "reconcile_required")
}

pub(super) fn mismatch() -> WorkError {
    WorkError::rejected(409, "result_mismatch")
}

pub(super) fn invalid_request() -> WorkError {
    WorkError::rejected(400, "invalid_request")
}

pub(super) fn opt_uuid(row: &Value, key: &str) -> Option<Uuid> {
    row[key].as_str().and_then(|raw| raw.parse().ok())
}

pub(crate) fn valid_key(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= 128
        && key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
}

pub(crate) fn is_int(value: &Value) -> bool {
    value.as_i64().is_some()
}

pub(crate) fn is_hex(value: &Value, len: usize) -> bool {
    value
        .as_str()
        .map(|raw| {
            raw.len() == len
                && raw
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        })
        .unwrap_or(false)
}

pub(crate) fn key_set(value: &Value, expected: &[&str]) -> bool {
    value
        .as_object()
        .map(|object| {
            object.len() == expected.len() && expected.iter().all(|key| object.contains_key(*key))
        })
        .unwrap_or(false)
}

pub(super) fn now_nanos() -> i128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos() as i128)
        .unwrap_or(i128::MAX)
}

/// _verification_failure: only the verifier's clean,
/// source-bound ancestry preflight failure. Returns the
/// failure document.
pub(crate) fn verification_failure(review: &Value) -> Result<Value, WorkError> {
    let verification = &review["verification"];
    if !verification.is_object() {
        return Err(not_reviewable());
    }
    let failure = &verification["delivery_failure"];
    if !failure.is_object() || !failure["build"].is_object() {
        return Err(not_reviewable());
    }
    let build = &failure["build"];
    let checks = &verification["checks"];
    let valid = key_set(
        failure,
        &[
            "version",
            "tested_candidate",
            "current_main",
            "build",
            "conflict_paths",
        ],
    ) && is_int(&failure["version"])
        && failure["version"] == json!(1)
        && is_hex(&failure["tested_candidate"], 40)
        && is_hex(&failure["current_main"], 40)
        && failure["conflict_paths"] == json!([])
        && key_set(
            build,
            &["provider", "job", "action_id", "queue_id", "build_number"],
        )
        && build["provider"].as_str() == Some("jenkins")
        && build["job"].as_str() == Some("forge-native-candidate")
        && build["action_id"]
            .as_str()
            .map(|raw| {
                raw.parse::<Uuid>()
                    .map(|id| id.to_string() == raw)
                    .unwrap_or(false)
            })
            .unwrap_or(false)
        && is_int(&build["build_number"])
        && build["build_number"].as_i64().unwrap_or(0) > 0
        && (build["queue_id"].is_null()
            || (is_int(&build["queue_id"]) && build["queue_id"].as_i64().unwrap_or(0) > 0))
        && verification["checks_passed"] == json!(false)
        && verification["cleanup_confirmed"] == json!(true)
        && verification["repair_requires_new_workspace"] == json!(true)
        && verification["integration_base"] == failure["current_main"]
        && checks
            .as_array()
            .map(|items| items.len() == 3)
            .unwrap_or(false)
        && checks
            .as_array()
            .map(|items| {
                let ids: Vec<&str> = items
                    .iter()
                    .filter_map(|check| check["check_id"].as_str())
                    .collect();
                ids.len() == 3
                    && ["make-ci", "browser-acceptance", "agent-runner-tests"]
                        .iter()
                        .all(|id| ids.contains(id))
            })
            .unwrap_or(false)
        && checks
            .as_array()
            .map(|items| {
                items.iter().all(|check| {
                    check["status"].as_str() == Some("not_run")
                        && check["head_sha"] == failure["tested_candidate"]
                })
            })
            .unwrap_or(false);
    let receipt = &review["finish_receipt"];
    if !receipt.is_object() || !receipt["outcome"].is_object() {
        return Err(not_reviewable());
    }
    let outcome = &receipt["outcome"];
    if !valid
        || review["finish_token"].is_null()
        || receipt["status"].as_str() != Some("handoff")
        || receipt["review_id"].as_str() != Some(&uuid_of(review, "review_id").to_string())
        || outcome["disposition"].as_str() != Some("handoff")
        || outcome["reason"] != review["reason"]
        || outcome["candidate_commit"] != review["candidate_commit"]
        || outcome["gate_manifest_sha256"] != review["gate_manifest_sha256"]
        || outcome["verification"] != *verification
    {
        return Err(not_reviewable());
    }
    let findings = outcome["findings"].as_array().ok_or_else(not_reviewable)?;
    let witnessed = findings.iter().any(|finding| {
        finding["diagnostic_code"].as_str() == Some("main_ancestor_required")
            && finding["check_id"].as_str() == Some("main-integration")
            && is_hex(&finding["evidence_digest"], 64)
            && finding["actual"]
                .as_str()
                .and_then(|raw| serde_json::from_str::<Value>(raw).ok())
                .map(|parsed| parsed == *failure)
                .unwrap_or(false)
    });
    if !witnessed {
        return Err(not_reviewable());
    }
    Ok(failure.clone())
}

/// require_owner_capability: a ready adapter must not admit
/// work against an older database whose separate
/// merge-failure path can renew automatic repair allowance.
pub(crate) fn require_owner_capability(tx: &mut dyn WorkflowTx) -> Result<(), WorkError> {
    let capability = tx
        .owner_capability()?
        .ok_or_else(|| WorkError::rejected(503, "unavailable"))?;
    let expected = json!({
        "policy": OWNER_CODE_RESUME,
        "schema_version": 26,
        "migration": "coding_owner_continuation",
        "same_task": true,
        "repair_fenced": true,
    });
    if capability != expected
        || !is_int(&capability["schema_version"])
        || capability["same_task"] != json!(true)
        || capability["repair_fenced"] != json!(true)
    {
        return Err(WorkError::rejected(503, "unavailable"));
    }
    Ok(())
}

/// _followup_replay: validate one recorded followup action
/// against the identical request and return its receipt.
pub(super) fn followup_replay(
    tx: &mut dyn WorkflowTx,
    task: &Value,
    action: &Value,
    request: &Value,
    digest: &str,
) -> Result<Value, WorkError> {
    let intent = &action["intent"];
    let finish = &action["finish_receipt"];
    if !intent.is_object() || !intent["request"].is_object() || !finish.is_object() {
        return Err(reconcile_required());
    }
    if intent["request"] != *request {
        return Err(WorkError::rejected(409, "idempotency_conflict"));
    }
    let peer = intent["peer_review_id"]
        .as_str()
        .and_then(|raw| raw.parse::<Uuid>().ok())
        .filter(|id| intent["peer_review_id"].as_str() == Some(&id.to_string()));
    let expected = json!({
        "project_alias": task["project_alias"],
        "task_id": task["id"],
        "base_revision": request["expected_revision"],
        "revision": request["expected_revision"].as_i64().unwrap_or(0) + 1,
        "status": "queued",
        "recipe_digest": intent["recipe_digest"],
    });
    let control = tx.control_receipt(
        text(task, "project_alias"),
        uuid_of(task, "id"),
        text(request, "idempotency_key"),
    )?;
    let sequence = intent["manual_source_sequence"].as_i64();
    let valid = peer.is_some()
        && text(action, "status") == "completed"
        && action["owner_id"].as_str() == Some(text(task, "owner_id"))
        && action["project_alias"] == task["project_alias"]
        && intent["policy"].as_str() == Some(OWNER_CODE_FOLLOWUP)
        && intent["workflow_id"].as_str() == Some(&uuid_of(task, "workflow_id").to_string())
        && action["source_key"].as_str()
            == Some(&followup_source_key(
                uuid_of(task, "workflow_id"),
                peer.unwrap_or_default(),
            ))
        && finish["status"].as_str() == Some("owner_continued")
        && finish["receipt"] == expected
        && sequence.map(|n| (2..=MAX_OWNER_SOURCE_ACTIONS as i64).contains(&n)) == Some(true)
        && intent["automatic_allowance_renewed"] == json!(false)
        && intent["auto_repair"] == json!(false)
        && is_hex(&intent["recipe_digest"], 64);
    let control_ok = control
        .as_ref()
        .map(|control| {
            control["action"].as_str() == Some("resume")
                && control["intent_digest"].as_str() == Some(digest)
                && control["base_revision"] == request["expected_revision"]
                && control["result_revision"].as_i64()
                    == request["expected_revision"].as_i64().map(|n| n + 1)
                && control["receipt_json"] == expected
        })
        .unwrap_or(false);
    if !valid || !control_ok {
        return Err(reconcile_required());
    }
    Ok(expected)
}

/// _owner_source_history: validate the immutable manual
/// source ledger, independent of live policy. Returns the
/// history rows oldest first.
pub(super) fn owner_source_history(
    flow: &WorkflowStore,
    tx: &mut dyn WorkflowTx,
    task: &Value,
    first: &Value,
) -> Result<Vec<Value>, WorkError> {
    let workflow_id = uuid_of(task, "workflow_id");
    let history = tx.owner_source_history(
        workflow_id,
        &owner_source_key(workflow_id),
        &format!("owner-code-resume-v2:{workflow_id}:%"),
        &[
            OWNER_CODE_RESUME.to_string(),
            OWNER_CODE_FOLLOWUP.to_string(),
        ],
        MAX_OWNER_SOURCE_ACTIONS as i64 + 1,
    )?;
    if history.is_empty()
        || history[0]["action_id"] != first["action_id"]
        || history.len() > MAX_OWNER_SOURCE_ACTIONS
    {
        return Err(reconcile_required());
    }
    let mut peers: Vec<String> = Vec::new();
    let mut previous: Option<Value> = None;
    for (index, action) in history.iter().enumerate() {
        let intent = &action["intent"];
        let finish = &action["finish_receipt"];
        if !intent.is_object()
            || !finish.is_object()
            || !intent["request"].is_object()
            || !finish["receipt"].is_object()
        {
            return Err(reconcile_required());
        }
        let request = &intent["request"];
        let receipt = &finish["receipt"];
        let policy = if index == 0 {
            OWNER_CODE_RESUME
        } else {
            OWNER_CODE_FOLLOWUP
        };
        let required_intent = [
            "policy_digest",
            "recipe_digest",
            "plan_decision_id",
            "plan_sha256",
            "plan_revisions",
            "repair_policy",
            "source_attempt_id",
            "source_result_sha256",
            "source_workspace_digest",
            "candidate_commit",
            "gate_manifest_sha256",
            "verification_sha256",
            "peer_review_id",
            "review_id",
            "target_sha256",
            "verdict_sha256",
            "reviewer_attempt_id",
            "reviewer_result_sha256",
            "repair_rounds",
            "stagnant_rounds",
            "review_round",
            "review_stagnant_rounds",
            "infrastructure_retries",
            "auto_repair",
        ];
        let ints_ok = [
            "plan_revisions",
            "repair_rounds",
            "stagnant_rounds",
            "review_round",
            "review_stagnant_rounds",
            "infrastructure_retries",
        ]
        .iter()
        .all(|key| {
            is_int(&intent[key])
                && intent[key].as_i64().map(|n| (0..(1i64 << 53)).contains(&n)) == Some(true)
        });
        let digests_ok = [
            "policy_digest",
            "recipe_digest",
            "plan_sha256",
            "source_result_sha256",
            "source_workspace_digest",
            "gate_manifest_sha256",
            "verification_sha256",
            "target_sha256",
            "verdict_sha256",
            "reviewer_result_sha256",
        ]
        .iter()
        .all(|key| is_hex(&intent[key], 64));
        if !required_intent.iter().all(|key| intent.get(*key).is_some())
            || !intent["repair_policy"].is_object()
            || !ints_ok
            || intent["auto_repair"].as_bool().is_none()
            || !digests_ok
        {
            return Err(reconcile_required());
        }
        let request_valid = key_set(
            request,
            &[
                "project_alias",
                "task_id",
                "expected_revision",
                "agent_profile",
                "reconciliation_receipt_id",
                "note",
                "idempotency_key",
            ],
        ) && is_int(&request["expected_revision"])
            && request["expected_revision"]
                .as_i64()
                .map(|n| (1..(1i64 << 53)).contains(&n))
                == Some(true)
            && request["reconciliation_receipt_id"]
                .as_str()
                .map(|raw| {
                    raw.parse::<Uuid>()
                        .map(|id| id.to_string() == raw)
                        .unwrap_or(false)
                })
                .unwrap_or(false)
            && request["idempotency_key"]
                .as_str()
                .map(valid_key)
                .unwrap_or(false)
            && request["note"]
                .as_str()
                .map(|note| !note.trim().is_empty() && note.len() <= 1536)
                .unwrap_or(false)
            && intent["peer_review_id"]
                .as_str()
                .map(|raw| {
                    raw.parse::<Uuid>()
                        .map(|id| id.to_string() == raw)
                        .unwrap_or(false)
                })
                .unwrap_or(false)
            && intent["review_id"]
                .as_str()
                .map(|raw| {
                    raw.parse::<Uuid>()
                        .map(|id| id.to_string() == raw)
                        .unwrap_or(false)
                })
                .unwrap_or(false);
        if !request_valid {
            return Err(reconcile_required());
        }
        let expected = json!({
            "project_alias": task["project_alias"],
            "task_id": task["id"],
            "base_revision": request["expected_revision"],
            "revision": request["expected_revision"].as_i64().unwrap_or(0) + 1,
            "status": "queued",
            "recipe_digest": intent["recipe_digest"],
        });
        let peer_id = opt_uuid(intent, "peer_review_id").unwrap_or_default();
        let key = if index == 0 {
            owner_source_key(workflow_id)
        } else {
            followup_source_key(workflow_id, peer_id)
        };
        let chain_ok = match &previous {
            None => true,
            Some(previous) => {
                intent["previous_owner_action_id"] == previous["action_id"]
                    && intent["previous_peer_review_id"] == previous["intent"]["peer_review_id"]
                    && intent["manual_source_sequence"].as_i64() == Some(index as i64 + 1)
                    && intent["automatic_allowance_renewed"] == json!(false)
                    && intent["auto_repair"] == json!(false)
                    && request["expected_revision"].as_i64().unwrap_or(0)
                        >= previous["finish_receipt"]["receipt"]["revision"]
                            .as_i64()
                            .unwrap_or(0)
                            + 2
                    && intent["source_attempt_id"] != previous["intent"]["source_attempt_id"]
            }
        };
        if text(action, "status") != "completed"
            || action["owner_id"].as_str() != Some(flow.config().owner.as_str())
            || action["project_alias"] != task["project_alias"]
            || action["source_key"].as_str() != Some(key.as_str())
            || intent["policy"].as_str() != Some(policy)
            || intent["workflow_id"].as_str() != Some(&workflow_id.to_string())
            || request["task_id"] != task["id"]
            || request["project_alias"] != task["project_alias"]
            || finish["status"].as_str() != Some("owner_continued")
            || *receipt != expected
            || peers
                .iter()
                .any(|peer| peer == intent["peer_review_id"].as_str().unwrap_or(""))
            || !chain_ok
        {
            return Err(reconcile_required());
        }
        let control = tx.control_receipt(
            text(task, "project_alias"),
            uuid_of(task, "id"),
            text(request, "idempotency_key"),
        )?;
        let digest = resume_intent_digest(
            text(request, "project_alias"),
            text(request, "task_id"),
            int_of(request, "expected_revision"),
            text(request, "agent_profile"),
            text(request, "reconciliation_receipt_id"),
            text(request, "note"),
        );
        let control_ok = control
            .as_ref()
            .map(|control| {
                control["action"].as_str() == Some("resume")
                    && control["base_revision"] == request["expected_revision"]
                    && control["result_revision"] == receipt["revision"]
                    && control["receipt_json"] == *receipt
                    && control["intent_digest"].as_str() == Some(digest.as_str())
            })
            .unwrap_or(false);
        if !control_ok {
            return Err(reconcile_required());
        }
        let source = tx
            .feedback_review(
                text(task, "project_alias"),
                uuid_of(task, "id"),
                opt_uuid(intent, "review_id").unwrap_or_default(),
            )?
            .ok_or_else(reconcile_required)?;
        let peer = tx
            .workflow_review(peer_id, false)?
            .ok_or_else(reconcile_required)?;
        if text(&peer, "status") != "decided"
            || text(&peer, "target_kind") != "code"
            || source["attempt_id"] != intent["source_attempt_id"]
            || source["source_revision"] != request["expected_revision"]
            || source["parent_result_sha256"] != intent["source_result_sha256"]
            || source["workspace_digest"] != intent["source_workspace_digest"]
            || source["candidate_commit"] != intent["candidate_commit"]
            || source["gate_manifest_sha256"] != intent["gate_manifest_sha256"]
            || sha256_canonical(&source["verification"]) != text(intent, "verification_sha256")
            || opt_uuid(&peer, "source_task_id") != opt_uuid(task, "id")
            || opt_uuid(&peer, "source_attempt_id") != opt_uuid(&source, "attempt_id")
            || opt_uuid(&peer, "source_review_id") != opt_uuid(&source, "review_id")
            || peer["source_revision"] != source["source_revision"]
            || peer["source_result_sha256"] != source["parent_result_sha256"]
            || peer["target_sha256"] != intent["target_sha256"]
            || peer["verdict_sha256"] != intent["verdict_sha256"]
            || peer["reviewer_attempt_id"].as_str() != intent["reviewer_attempt_id"].as_str()
            || peer["reviewer_result_sha256"] != intent["reviewer_result_sha256"]
            || !peer["verdict_json"].is_string()
            || sha256_hex(text(&peer, "verdict_json").as_bytes()) != text(&peer, "verdict_sha256")
        {
            return Err(reconcile_required());
        }
        let target = parse_review_target(
            text(&peer, "target_json").as_bytes(),
            text(&peer, "target_sha256"),
        )
        .map_err(|_| reconcile_required())?;
        let verdict = parse_review_verdict(text(&peer, "verdict_json").as_bytes(), &target)
            .map_err(|_| reconcile_required())?;
        if text(&verdict, "decision") != "revise"
            || verdict["findings"].as_array().map(|f| f.is_empty()) != Some(false)
        {
            return Err(reconcile_required());
        }
        let source_artifact = tx.artifact(uuid_of(task, "id"), uuid_of(&source, "attempt_id"))?;
        let critic_artifact = tx.artifact(
            uuid_of(&peer, "reviewer_task_id"),
            uuid_of(&peer, "reviewer_attempt_id"),
        )?;
        if source_artifact["result_sha256"] != source["parent_result_sha256"]
            || critic_artifact["content"] != peer["verdict_json"]
        {
            return Err(reconcile_required());
        }
        let rec = tx.receipt_by_id(
            uuid_of(task, "id"),
            opt_uuid(request, "reconciliation_receipt_id").unwrap_or_default(),
        )?;
        let Some(rec) = rec else {
            return Err(reconcile_required());
        };
        let attempt = tx.attempt(
            uuid_of(task, "id"),
            opt_uuid(&source, "attempt_id").unwrap_or_default(),
        )?;
        let Some(attempt) = attempt else {
            return Err(reconcile_required());
        };
        let proof = &rec["stop_proof"];
        let checked = proof["checked_at"].as_str().and_then(parse_ts);
        let peer_updated = peer["updated_at"].as_str();
        let timing_ok = peer_updated
            .map(|updated| {
                rec["created_at"].as_str() >= Some(updated)
                    && action["created_at"].as_str() >= rec["created_at"].as_str()
            })
            .unwrap_or(false)
            && checked
                .map(|checked| {
                    peer["updated_at"]
                        .as_str()
                        .and_then(parse_ts)
                        .map(|floor| floor <= checked && checked <= now_nanos())
                        .unwrap_or(false)
                })
                .unwrap_or(false);
        if rec["attempt_id"] != source["attempt_id"]
            || rec["task_revision"] != source["source_revision"]
            || rec["workspace_digest"] != source["workspace_digest"]
            || rec["receipt_id"] == source["reconciliation_receipt_id"]
            || !timing_ok
            || proof["scope_stopped"] != json!(true)
            || proof["source"].as_str() != Some("systemd")
            || proof["unit_name"] != attempt["unit_name"]
            || text(&attempt, "phase") != "stopped"
            || bool_of(&attempt, "reservation_active")
            || !attempt["lease_expires_at"].is_null()
            || attempt["result_sha256"] != source["parent_result_sha256"]
            || attempt["recipe_digest"] != intent["recipe_digest"]
        {
            return Err(reconcile_required());
        }
        peers.push(intent["peer_review_id"].as_str().unwrap_or("").to_string());
        previous = Some(action.clone());
    }
    Ok(history)
}

/// The review_decide request document (the command's fields
/// with stringified ids and emptied findings).
pub(super) fn review_request_doc(command: &ReviewDecideRequest) -> Value {
    json!({
        "project_alias": command.project_alias,
        "task_id": command.task_id.to_string(),
        "expected_revision": command.expected_revision,
        "review_id": command.review_id.to_string(),
        "decision": command.decision.as_str(),
        "agent_profile": command.agent_profile,
        "note": command.note,
        "idempotency_key": command.idempotency_key,
        "findings": [],
        "verified_finding_ids": [],
    })
}
