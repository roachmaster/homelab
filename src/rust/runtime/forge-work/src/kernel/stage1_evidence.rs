//! Typed contracts and frozen-policy codecs for authenticated Stage-1 evidence authority.

use super::types::{validate_identifier, ArtifactBlob, KernelError};
use crate::branch_guardian::feature_merge::{EvidenceRule, FeatureMergePolicy};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use uuid::Uuid;

pub const STAGE1_FEATURE_MERGE_POLICY_KIND: &str = "stage1_feature_merge";
pub const STAGE1_VERIFY_CAPABILITY: &str = "ci.verify.execute";
pub const STAGE1_EVIDENCE_NODE_KIND: &str = "stage1.evidence";
pub const MAX_STAGE1_REPORT_BYTES: usize = 16 * 1024;

/// Shared, administrative, or reader PostgreSQL roles structurally excluded from
/// `forge_kernel.principal_session_bindings` by migration 0092.
pub const EXCLUDED_SHARED_VERIFIER_DB_ROLES: [&str; 13] = [
    "forge_agent_owner",
    "forge_agent",
    "forge_coding_worker",
    "forge_coding_reconciler",
    "forge_gpu_worker",
    "forge_pg_proxy",
    "forge_event_relay",
    "forge_workspace_supervisor",
    "muse_proxy_writer",
    "muse_events",
    "homelab_mcp",
    "public",
    "postgres",
];

pub fn is_excluded_shared_db_role(db_role: &str) -> bool {
    EXCLUDED_SHARED_VERIFIER_DB_ROLES.contains(&db_role)
}

/// Which of the two Stage-1 evidence rules an attested artifact satisfies.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage1EvidenceRule {
    UnitTestRun,
    ComponentTestReport,
}

impl Stage1EvidenceRule {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::UnitTestRun => "unit_test_run",
            Self::ComponentTestReport => "component_test_report",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, KernelError> {
        match raw {
            "unit_test_run" => Ok(Self::UnitTestRun),
            "component_test_report" => Ok(Self::ComponentTestReport),
            _ => Err(KernelError::Validation(format!(
                "unknown Stage-1 evidence_rule `{raw}`"
            ))),
        }
    }
}

/// Typed request to append one authenticated Stage-1 evidence sub-event and attestation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stage1EvidenceAppendInput {
    pub correlation_id: Uuid,
    pub expected_version: i64,
    pub expected_last_seq: i64,
    pub sub_event_id: Uuid,
    pub node_name: String,
    /// Optional caller-supplied actor claim. The database derives the persisted
    /// `actor_id` strictly from `session_user` via `principal_session_bindings`;
    /// if `Some`, any mismatch with the authenticated principal is rejected.
    pub claimed_actor_id: Option<String>,
    pub idempotency_key: String,
    pub causation_ids: Vec<Uuid>,
    pub stage: String,
    pub locator: String,
    pub evidence_rule: Stage1EvidenceRule,
    pub suite: String,
    pub execution_profile: String,
    pub policy_version: String,
    pub candidate_tree_sha: String,
    pub artifact: ArtifactBlob,
    pub now_unix_ms: i64,
}

impl Stage1EvidenceAppendInput {
    pub fn validate(&self) -> Result<(), KernelError> {
        if self.correlation_id.is_nil() || self.sub_event_id.is_nil() {
            return Err(KernelError::Validation(
                "correlation_id and sub_event_id must be non-nil UUIDs".into(),
            ));
        }
        if self.expected_version < 1 || self.expected_last_seq < 1 {
            return Err(KernelError::Validation(
                "expected_version and expected_last_seq must be >= 1".into(),
            ));
        }
        validate_identifier("node_name", &self.node_name, 96)?;
        validate_identifier("idempotency_key", &self.idempotency_key, 128)?;
        if let Some(actor) = &self.claimed_actor_id {
            if actor.trim().is_empty() || actor.len() > 128 {
                return Err(KernelError::Validation(
                    "claimed_actor_id must be 1..=128 non-blank bytes".into(),
                ));
            }
        }
        validate_stage1_fields(
            &self.stage,
            &self.locator,
            self.evidence_rule.as_str(),
            &self.suite,
            &self.execution_profile,
            &self.policy_version,
            &self.candidate_tree_sha,
        )?;
        self.artifact.validate()?;
        if self.artifact.body.is_empty() || self.artifact.body.len() > MAX_STAGE1_REPORT_BYTES {
            return Err(KernelError::Validation(format!(
                "Stage-1 evidence artifact must be 1..={MAX_STAGE1_REPORT_BYTES} bytes"
            )));
        }
        Ok(())
    }
}

/// Receipt returned after committing an authenticated Stage-1 evidence sub-event.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stage1EvidenceReceipt {
    pub correlation_id: Uuid,
    pub version: i64,
    pub seq: i64,
    pub sub_event_id: Uuid,
    pub authenticated_principal: String,
    pub authenticated_db_role: String,
    pub policy_digest: String,
    pub artifact_sha256: String,
}

pub fn validate_stage1_fields(
    stage: &str,
    locator: &str,
    evidence_rule: &str,
    suite: &str,
    execution_profile: &str,
    policy_version: &str,
    candidate_tree_sha: &str,
) -> Result<(), KernelError> {
    if stage.is_empty()
        || stage.len() > 64
        || !stage.as_bytes()[0].is_ascii_lowercase()
        || !stage.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'.' | b'-')
        })
    {
        return Err(KernelError::Validation(format!(
            "stage `{stage}` must match ^[a-z][a-z0-9_.-]{{0,63}}$"
        )));
    }
    if locator.is_empty() || locator.len() > 512 || !locator.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(KernelError::Validation(format!(
            "locator `{locator}` must be 1..=512 ASCII graphic characters"
        )));
    }
    Stage1EvidenceRule::parse(evidence_rule)?;
    for (field, val) in [
        ("suite", suite),
        ("execution_profile", execution_profile),
        ("policy_version", policy_version),
    ] {
        if val.trim().is_empty() || val.len() > 128 {
            return Err(KernelError::Validation(format!(
                "{field} must be 1..=128 non-blank bytes"
            )));
        }
    }
    if candidate_tree_sha.len() != 40
        || !candidate_tree_sha
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(KernelError::Validation(format!(
            "candidate_tree_sha `{candidate_tree_sha}` must be 40 lowercase hex characters"
        )));
    }
    Ok(())
}

/// Serialize a `FeatureMergePolicy` into the canonical `forge_kernel.frozen_policies`
/// (`policy_kind = 'stage1_feature_merge'`) JSON representation and its SHA-256 hex digest.
pub fn frozen_feature_merge_policy_json(
    policy: &FeatureMergePolicy,
) -> Result<(String, Value), KernelError> {
    if policy.version.trim().is_empty() || policy.version.len() > 128 {
        return Err(KernelError::Validation(
            "feature merge policy version must be 1..=128 non-blank bytes".into(),
        ));
    }
    for (name, rule) in [
        ("unit_test_run", &policy.unit_test_run),
        ("component_test_report", &policy.component_test_report),
    ] {
        for (field, value) in [
            ("suite", rule.suite.as_str()),
            ("execution_profile", rule.execution_profile.as_str()),
            ("verifier", rule.verifier.as_str()),
        ] {
            if value.trim().is_empty() || value.len() > 128 {
                return Err(KernelError::Validation(format!(
                    "{name}.{field} must be 1..=128 non-blank bytes"
                )));
            }
        }
    }
    let spec = json!({
        "schema_version": 1,
        "policy_version": policy.version,
        "unit_test_run": {
            "suite": policy.unit_test_run.suite,
            "execution_profile": policy.unit_test_run.execution_profile,
            "verifier": policy.unit_test_run.verifier,
        },
        "component_test_report": {
            "suite": policy.component_test_report.suite,
            "execution_profile": policy.component_test_report.execution_profile,
            "verifier": policy.component_test_report.verifier,
        },
    });
    let digest = format!("{:x}", Sha256::digest(spec.to_string().as_bytes()));
    Ok((digest, spec))
}

/// Strictly decode a `forge_kernel.frozen_policies` row into `FeatureMergePolicy`.
pub fn parse_frozen_feature_merge_policy(
    policy_kind: &str,
    spec: &Value,
) -> Result<FeatureMergePolicy, KernelError> {
    if policy_kind != STAGE1_FEATURE_MERGE_POLICY_KIND {
        return Err(KernelError::Validation(format!(
            "unexpected frozen policy_kind `{policy_kind}`, expected `{STAGE1_FEATURE_MERGE_POLICY_KIND}`"
        )));
    }
    let obj = expect_exact_keys(
        spec,
        STAGE1_FEATURE_MERGE_POLICY_KIND,
        &[
            "schema_version",
            "policy_version",
            "unit_test_run",
            "component_test_report",
        ],
    )?;
    let schema_version = obj
        .get("schema_version")
        .and_then(Value::as_u64)
        .ok_or_else(|| KernelError::PayloadCodec("missing u64 `schema_version`".into()))?;
    if schema_version != 1 {
        return Err(KernelError::PayloadCodec(format!(
            "unsupported stage1_feature_merge schema_version `{schema_version}`"
        )));
    }
    let version = req_non_blank(obj, "policy_version")?;
    let unit_test_run = parse_rule(
        obj.get("unit_test_run")
            .ok_or_else(|| KernelError::PayloadCodec("missing `unit_test_run`".into()))?,
        "unit_test_run",
    )?;
    let component_test_report = parse_rule(
        obj.get("component_test_report")
            .ok_or_else(|| KernelError::PayloadCodec("missing `component_test_report`".into()))?,
        "component_test_report",
    )?;
    Ok(FeatureMergePolicy {
        version,
        unit_test_run,
        component_test_report,
    })
}

fn parse_rule(val: &Value, ctx: &str) -> Result<EvidenceRule, KernelError> {
    let obj = expect_exact_keys(val, ctx, &["suite", "execution_profile", "verifier"])?;
    Ok(EvidenceRule {
        suite: req_non_blank(obj, "suite")?,
        execution_profile: req_non_blank(obj, "execution_profile")?,
        verifier: req_non_blank(obj, "verifier")?,
    })
}

fn expect_exact_keys<'a>(
    val: &'a Value,
    ctx: &str,
    allowed: &[&str],
) -> Result<&'a Map<String, Value>, KernelError> {
    let obj = val
        .as_object()
        .ok_or_else(|| KernelError::PayloadCodec(format!("{ctx} must be JSON object")))?;
    for key in obj.keys() {
        if !allowed.iter().any(|k| k == key) {
            return Err(KernelError::PayloadCodec(format!(
                "unknown field `{key}` in `{ctx}`"
            )));
        }
    }
    Ok(obj)
}

fn req_non_blank(obj: &Map<String, Value>, key: &str) -> Result<String, KernelError> {
    let s = obj
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| KernelError::PayloadCodec(format!("missing string `{key}`")))?;
    if s.trim().is_empty() || s.len() > 128 {
        return Err(KernelError::PayloadCodec(format!(
            "`{key}` must be 1..=128 non-blank bytes"
        )));
    }
    Ok(s.to_string())
}
