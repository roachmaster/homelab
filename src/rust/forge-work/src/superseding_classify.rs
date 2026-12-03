//! Narrow verdict-defect classifiers (work_superseding_review.py):
//! they return bounded diagnostics only, never a repaired verdict,
//! findings, decision or approval. Plus the reviewer-correction
//! source key and note builder (work_reviewer_correction.py).

use serde_json::{json, Map, Value};

use crate::canonical::canonical_json;
use crate::peer_review::{validate_live_review_verdict, MAX_VERDICT_BYTES, PLAN_FINDINGS_CHECK};
use crate::strict_json::parse_strict;

const VERDICT_FIELDS: [&str; 13] = [
    "version",
    "workflow_id",
    "workflow_review_id",
    "target_kind",
    "source_task_id",
    "source_attempt_id",
    "source_result_sha256",
    "source_revision",
    "context_sha256",
    "decision",
    "summary",
    "findings",
    "attested_finding_ids",
];

fn parse_verdict_document(raw: &str) -> Option<Map<String, Value>> {
    if raw.is_empty() || raw.len() > MAX_VERDICT_BYTES {
        return None;
    }
    let value = parse_strict(raw).ok()?;
    let object = value.as_object()?;
    if object.len() != VERDICT_FIELDS.len()
        || !VERDICT_FIELDS.iter().all(|key| object.contains_key(*key))
    {
        return None;
    }
    Some(object.clone())
}

/// Return bounded diagnostics only when the context field is the
/// sole fault.
pub fn classify_context_transcription(raw: &str, target: &Value) -> Option<Value> {
    let value = parse_verdict_document(raw)?;
    let actual = value["context_sha256"].as_str()?;
    let expected = target["_context_sha256"].as_str()?;
    if actual == expected {
        return None;
    }
    // This clone exists only in memory. Never return or persist the
    // repaired verdict, findings, decision or any approval derived
    // from this parse.
    let mut hypothetical = value.clone();
    hypothetical.insert("context_sha256".to_string(), json!(expected));
    let serialized = canonical_json(&Value::Object(hypothetical));
    validate_live_review_verdict(serialized.as_bytes(), target).ok()?;
    Some(json!({
        "check": "verdict.identity.context_sha256",
        "reason": "context_digest_transcription",
        "expected_length": 64,
        "actual_length": actual.chars().count(),
        "actual_is_lowercase_hex": crate::validation::is_digest(&json!(actual)),
    }))
}

/// Classify an admitted plan revision that lacks actionable findings.
pub fn classify_plan_findings(raw: &str, target: &Value) -> Option<Value> {
    let failure = validate_live_review_verdict(raw.as_bytes(), target).err()?;
    (failure.check.as_deref() == Some(PLAN_FINDINGS_CHECK)).then(|| {
        json!({
            "check": PLAN_FINDINGS_CHECK,
            "reason": "plan_revision_findings_incomplete",
        })
    })
}

/// Recognize misplaced known IDs without accepting a changed verdict.
pub fn classify_revision_attestations(raw: &str, target: &Value) -> Option<Value> {
    let value = parse_verdict_document(raw)?;
    if target["target_kind"].as_str() != Some("code")
        || value["decision"].as_str() != Some("revise")
        || value["context_sha256"] != target["_context_sha256"]
    {
        return None;
    }
    let ids = value["attested_finding_ids"].as_array()?;
    if ids.is_empty()
        || ids.len() > 32
        || ids.iter().any(|item| !item.is_string())
        || ids
            .iter()
            .map(|item| item.as_str().unwrap_or_default())
            .collect::<std::collections::BTreeSet<_>>()
            .len()
            != ids.len()
    {
        return None;
    }
    let open_ids: std::collections::BTreeSet<&str> = target["findings"]
        .as_array()?
        .iter()
        .filter(|finding| finding["status"].as_str() == Some("open"))
        .filter_map(|finding| finding["finding_id"].as_str())
        .collect();
    if !ids
        .iter()
        .all(|item| open_ids.contains(item.as_str().unwrap_or_default()))
    {
        return None;
    }
    let mut hypothetical = value.clone();
    hypothetical.insert("attested_finding_ids".to_string(), json!([]));
    let serialized = canonical_json(&Value::Object(hypothetical));
    validate_live_review_verdict(serialized.as_bytes(), target).ok()?;
    Some(json!({
        "check": "verdict.attested_finding_ids",
        "reason": "revision_attestations_not_empty",
        "actual_count": ids.len(),
        "required_count": 0,
    }))
}

pub fn correction_source_key(peer_id: &uuid::Uuid, attempt_id: &uuid::Uuid) -> String {
    format!("peer-reviewer-correction:{peer_id}:{attempt_id}")
}

/// The note that accompanies a re-queue after an incomplete
/// approval; falls back to counts plus a bounded preview when the
/// full ID list would overflow the note field's 2048 bytes.
pub fn correction_note(required: &[String], missing: &[String], target_sha256: &str) -> String {
    const OUTPUT: &str = " Return ONLY the same exact source-bound JSON verdict, no Markdown.";
    const INSTRUCTION: &str = "Your approval was incomplete. Independently attest ALL target findings whose status is open, not just the previously missing IDs. Inspect the unchanged target and use its passed CI as evidence; never forge or waive checks. If any finding cannot be validated, return revise or escalate. Do not edit source or rerun CI. ";
    let full = format!(
        "{INSTRUCTION}Required IDs: {}. Missing IDs: {}.{OUTPUT}",
        required.join(", "),
        missing.join(", ")
    );
    if full.len() <= 2048 {
        return full;
    }
    let mut note = format!(
        "{INSTRUCTION}Exact required IDs ({}) are ALL open IDs in target {target_sha256}. Missing count: {}. Missing preview: ",
        required.len(),
        missing.len()
    );
    for identity in missing {
        if format!("{note}{identity}, ...{OUTPUT}").len() > 2048 {
            break;
        }
        note.push_str(identity);
        note.push_str(", ");
    }
    format!("{note}...{OUTPUT}")
}

#[cfg(test)]
#[path = "superseding_classify_test.rs"]
mod tests;
