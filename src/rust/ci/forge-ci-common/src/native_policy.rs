//! Pure native v4 Jenkins policy. Historical v1-v3 plans are defined separately.
//! Construction and descriptor hashing perform no process, file or network I/O.

use serde_json::{json, Map, Value};

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeCiPhase {
    pub phase_id: String,
    pub kind: String,
    pub argv: Vec<String>,
    pub logical_gate: String,
}

fn phase(phase_id: &str, kind: &str, argv: &[&str], logical_gate: &str) -> NativeCiPhase {
    NativeCiPhase {
        phase_id: phase_id.to_string(),
        kind: kind.to_string(),
        argv: argv.iter().map(|item| item.to_string()).collect(),
        logical_gate: logical_gate.to_string(),
    }
}

fn variant_flags(package: &str, features: &str) -> Vec<String> {
    vec![
        format!("PACKAGE={package}"),
        format!("FEATURES={features}"),
        "ALL_FEATURES=0".to_string(),
        "NO_DEFAULT_FEATURES=1".to_string(),
    ]
}

fn make_phase(phase_id: &str, kind: &str, target: &str, flags: &[String]) -> NativeCiPhase {
    let mut argv = vec!["/usr/bin/make".to_string(), target.to_string()];
    argv.extend(flags.iter().cloned());
    NativeCiPhase {
        phase_id: phase_id.to_string(),
        kind: kind.to_string(),
        argv,
        logical_gate: "check".to_string(),
    }
}

forge_macros::render_template!(
    "ci/forge-ci-common/resources/native_policy.yaml",
    "ci/forge-ci-common/templates/native_policy.tmpl",
    "ci/forge-ci-common/resources/native_policy.schema.yaml",
);

fn is_int(value: &Value) -> bool {
    value.as_i64().is_some() || value.as_u64().is_some()
}

/// Bind observed exit codes to the closed plan, never to stdout
/// markers. Returns the stage-evidence object
/// `{failure_kind, passed_kinds, phase_results}`.
pub fn native_stage_evidence(
    branch_scope: &str,
    checks: &Value,
    failure: Option<&str>,
) -> Result<Value, String> {
    let phases = native_phases_for_scope(branch_scope)?;
    if let Some(reason) = failure {
        if reason.is_empty() {
            return Err("Invalid typed phase failure reason".to_string());
        }
    }
    let checks = checks
        .as_array()
        .filter(|items| items.len() <= phases.len())
        .ok_or_else(|| "Invalid v4 phase execution count".to_string())?;
    let mut records: Vec<Value> = Vec::new();
    for (index, check) in checks.iter().enumerate() {
        let phase = &phases[index];
        let object = check.as_object();
        let valid = object.is_some_and(|object| {
            object.len() == 3
                && object.contains_key("index")
                && object.contains_key("argv")
                && object.contains_key("returncode")
                && is_int(&object["index"])
                && object["index"].as_i64() == Some(index as i64)
                && object["argv"]
                    == Value::Array(
                        phase
                            .argv
                            .iter()
                            .map(|item| Value::String(item.clone()))
                            .collect(),
                    )
                && is_int(&object["returncode"])
                && object["returncode"]
                    .as_i64()
                    .is_some_and(|code| (-255..=255).contains(&code))
                && (index == checks.len() - 1 || object["returncode"].as_i64() == Some(0))
        });
        if !valid {
            return Err("Phase result does not match actual closed execution order".to_string());
        }
        let mut record = Map::new();
        record.insert("index".to_string(), json!(index));
        record.insert("phase_id".to_string(), json!(phase.phase_id));
        record.insert("kind".to_string(), json!(phase.kind));
        record.insert("argv".to_string(), check["argv"].clone());
        record.insert("returncode".to_string(), check["returncode"].clone());
        records.push(Value::Object(record));
    }
    let failed: Option<Value> = records
        .last()
        .filter(|record| record["returncode"].as_i64() != Some(0))
        .cloned();
    if failure.is_none() && (failed.is_some() || records.len() != phases.len()) {
        return Err("Incomplete phase execution cannot claim success".to_string());
    }
    let mut passed: Vec<&str> = Vec::new();
    for phase in &phases {
        if passed.contains(&phase.kind.as_str()) {
            continue;
        }
        let kind_phases: Vec<usize> = phases
            .iter()
            .enumerate()
            .filter(|(_, item)| item.kind == phase.kind)
            .map(|(index, _)| index)
            .collect();
        if kind_phases.iter().all(|index| {
            *index < records.len() && records[*index]["returncode"].as_i64() == Some(0)
        }) {
            passed.push(phase.kind.as_str());
        }
    }
    passed.sort_unstable();
    let records_value = Value::Array(records);
    if failure == Some("source_changed_during_checks") {
        return Ok(json!({
            "failure_kind": "verification",
            "passed_kinds": [],
            "phase_results": records_value,
        }));
    }
    // The failed record's kind is one of the closed phase kinds by
    // construction; resolve it directly from the record.
    let kind: Option<String> = if matches!(
        failure,
        Some("cancelled_or_timed_out")
            | Some("verification_unavailable")
            | Some("deadline_exceeded")
            | Some("gate_manifest_mismatch")
    ) {
        Some("infrastructure".to_string())
    } else if let Some(record) = failed {
        let code = record["returncode"].as_i64().unwrap_or(0);
        if code == 124 || code < 0 {
            Some("infrastructure".to_string())
        } else {
            Some(
                record["kind"]
                    .as_str()
                    .unwrap_or("infrastructure")
                    .to_string(),
            )
        }
    } else if failure.is_some() {
        Some("verification".to_string())
    } else {
        None
    };
    Ok(json!({
        "failure_kind": kind,
        "passed_kinds": passed,
        "phase_results": records_value,
    }))
}

fn scope_kind(scope: &str) -> Result<&'static str, String> {
    if scope == "main" {
        return Ok("main");
    }
    if scope == "detached" {
        return Ok("branch");
    }
    let slug = scope
        .strip_prefix("branch/")
        .ok_or("Invalid native CI scope")?;
    let edge = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit();
    if slug.is_empty()
        || slug.len() > 58
        || slug.contains("..")
        || !slug.starts_with(edge)
        || !slug.ends_with(edge)
        || !slug
            .chars()
            .all(|c| edge(c) || matches!(c, '.' | '_' | '-'))
    {
        return Err("Invalid native CI scope".into());
    }
    Ok("branch")
}
pub fn native_phases_for_scope(scope: &str) -> Result<Vec<NativeCiPhase>, String> {
    scope_kind(scope)?;
    Ok(phases_for_scope(scope))
}
pub fn native_gate_contract(scope: &str) -> Result<String, String> {
    scope_kind(scope)?;
    Ok(format!("{NATIVE_PROFILE}:{scope}"))
}
/// Admit a protected main result for release consumers using the verifier's
/// own ordered checks and derived phase evidence. Callers establish file
/// custody and bind the returned evidence to their artifact or release order.
pub fn verify_main_release_receipt(
    receipt: &Value,
    action: &str,
    commit: &str,
) -> Result<(), String> {
    let hex = |text: &str, length| {
        text.len() == length && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    };
    if !hex(commit, 40)
        || action.is_empty()
        || receipt["version"] != 4
        || receipt["verification_profile"] != NATIVE_PROFILE
        || receipt["gate_manifest_sha256"] != native_gate_contract("main")?
        || receipt["action_id"] != action
        || receipt["branch_scope"] != "main"
        || receipt["candidate_commit"] != commit
        || receipt["expected_main"] != commit
        || !receipt["candidate_tree"]
            .as_str()
            .is_some_and(|s| hex(s, 40))
        || !receipt["request_sha256"]
            .as_str()
            .is_some_and(|s| hex(s, 64))
        || receipt["status"] != "passed"
        || receipt["cleanup_confirmed"] != true
        || receipt["coverage"] != native_coverage("main")?
    {
        return Err("receipt does not prove full verification of this main source".into());
    }
    verify_passing_main_phases(receipt)
}

/// The protected result and the post-merge provider's projected receipt carry
/// the same ordered phase witnesses. A successful process exit alone cannot
/// release a main verification reservation.
pub fn verify_passing_main_phases(receipt: &Value) -> Result<(), String> {
    verify_passing_phases("main", receipt)
}

/// Validate all executed phases against the installed scope policy before a
/// protected result can authorize a branch or main write.
pub fn verify_passing_phases(scope: &str, receipt: &Value) -> Result<(), String> {
    if receipt.get("failure") != Some(&Value::Null) {
        return Err(format!(
            "native {scope} receipt lacks a successful completion"
        ));
    }
    let phases = native_stage_evidence(scope, &receipt["checks"], None)?;
    for key in ["phase_results", "passed_kinds", "failure_kind"] {
        if receipt.get(key) != phases.get(key) {
            return Err(format!("protected {scope} receipt has inconsistent {key}"));
        }
    }
    Ok(())
}

/// Every admitted non-main source must produce a candidate-bound line measurement.
pub fn requires_workspace_line_coverage(scope: &str) -> Result<bool, String> {
    Ok(scope_kind(scope)? == "branch")
}

pub fn native_coverage(scope: &str) -> Result<Value, String> {
    let branch = requires_workspace_line_coverage(scope)?;
    Ok(coverage_for_pipeline(if branch {
        crate::pipeline_policy::PipelineScope::Branch
    } else {
        crate::pipeline_policy::PipelineScope::Main
    }))
}

/// Coverage scope labels persisted by the native v4 protocol.
pub fn coverage_for_pipeline(scope: crate::pipeline_policy::PipelineScope) -> Value {
    let kind = match scope {
        crate::pipeline_policy::PipelineScope::Branch => "branch",
        crate::pipeline_policy::PipelineScope::Main => "main",
    };
    json!({"scope":kind,"browser":if kind=="main"{"required"}else{"not_run"},
        "database":if kind=="main"{"required_zero_skips"}else{"not_run"},
        "backend_suites":if kind=="main"{"rust"}else{"rust_memory"}})
}
pub fn native_policy_descriptor() -> Value {
    sorted_json(json!({"version":2,"verification_profile":NATIVE_PROFILE,
        "protected_paths":NATIVE_PROTECTED_PATHS,"protected_prefixes":NATIVE_PROTECTED_PREFIXES,
        "protected_basenames":NATIVE_PROTECTED_BASENAMES,"protected_substrings":NATIVE_PROTECTED_SUBSTRINGS,
        "protected_name_prefixes":NATIVE_PROTECTED_NAME_PREFIXES,
        "main_release_inputs":{"roles":crate::release_inputs::roles(),
            "build":crate::release_inputs::build_arguments(),"inventory_version":1},
        "branch_workspace_measurement":{
            "collector":"cargo-llvm-cov","collector_version":"0.9.2","workspace":"src/rust/Cargo.toml",
            "test":crate::workspace_coverage::BUILD_AND_TEST,
            "prebuild_runner":crate::workspace_coverage::PREBUILD_RUNNER,"precompiled_object_inventory":1,"separate_auxiliary_target":true,
            "fresh_raw_profile":crate::workspace_coverage::RAW_PROFILE,
            "report":crate::workspace_coverage::REPORT,"disable_disposable_postgres":true,
            "exclusive_line_percent":crate::pipeline_policy::branch_line_threshold().exclusive_percent()
        },
        "branch_phases":phases_for_scope("branch/descriptor"),"main_phases":phases_for_scope("main"),
        "branch_coverage":native_coverage("branch/descriptor").expect("fixed scope"),
        "main_coverage":native_coverage("main").expect("fixed scope")}))
}
/// This descriptor is staged independently from the historical single-root policy.
pub fn peer_policy_descriptor() -> Value {
    peer_descriptor(crate::release_inputs::PeerBuild::StudioWorker)
}

pub fn cutover_policy_descriptor() -> Value {
    peer_descriptor(crate::release_inputs::PeerBuild::CargoCutover)
}

fn peer_descriptor(build: crate::release_inputs::PeerBuild) -> Value {
    let mut descriptor = native_policy_descriptor();
    descriptor["version"] = json!(match build {
        crate::release_inputs::PeerBuild::CargoCutover => 3,
        crate::release_inputs::PeerBuild::StudioWorker => 4,
    });
    descriptor["main_release_inputs"] = json!({
        "inventory_version": 2, "roles": crate::release_inputs::roles(),
        "workspaces": crate::release_inputs::PEER_WORKSPACES,
        "index_sha256": sha256_bytes(crate::release_inputs::INDEX_BYTES),
        "workspace_map": "SHA-256 of compact sorted JSON keyed by workspace, with lock_sha256 and manifest_sha256",
        "steps": crate::release_inputs::peer::build_steps(build),
    });
    descriptor["branch_workspace_measurement"] = crate::workspace_coverage::peer_policy();
    sorted_json(descriptor)
}

fn sha256_bytes(raw: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    format!("{:x}", Sha256::digest(raw))
}

pub fn peer_policy_sha256() -> String {
    static DIGEST: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
        sha256_bytes(&serde_json::to_vec(&peer_policy_descriptor()).expect("closed peer policy"))
    });
    DIGEST.clone()
}
/// Immutable identity of the Phase 4 peer descriptor, used only to read past evidence.
pub fn cutover_policy_sha256() -> &'static str {
    include_str!(
        "../../../../resources/deploy/k8s/charts/forge-native-ci/files/peer-policy-cutover.sha256"
    )
    .trim()
}
fn sorted_json(value: Value) -> Value {
    match value {
        Value::Object(object) => {
            let mut entries: Vec<_> = object.into_iter().collect();
            entries.sort_by(|a, b| a.0.cmp(&b.0));
            Value::Object(
                entries
                    .into_iter()
                    .map(|(key, value)| (key, sorted_json(value)))
                    .collect(),
            )
        }
        Value::Array(values) => Value::Array(values.into_iter().map(sorted_json).collect()),
        scalar => scalar,
    }
}
pub fn native_policy_sha256() -> String {
    use sha2::{Digest, Sha256};
    let raw = serde_json::to_vec(&native_policy_descriptor()).expect("closed JSON policy");
    format!("{:x}", Sha256::digest(raw))
}
/// Compute the real canonical SHA-256 gate manifest digest for `branch_scope`.
pub fn native_manifest_sha256(branch_scope: &str) -> Result<String, String> {
    native_manifest_sha256_for_policy(branch_scope, &native_policy_sha256())
}

pub fn native_manifest_sha256_for_policy(
    branch_scope: &str,
    policy_sha256: &str,
) -> Result<String, String> {
    use sha2::{Digest, Sha256};
    if policy_sha256 != native_policy_sha256()
        && crate::release_inputs::PeerBuild::for_policy(policy_sha256).is_none()
    {
        return Err("unrecognized installed policy".into());
    }
    let gate_profile_ref = native_gate_contract(branch_scope)?;
    let phases = native_phases_for_scope(branch_scope)?;
    let coverage = native_coverage(branch_scope)?;
    let doc = sorted_json(json!({
        "version": 1,
        "verification_profile": NATIVE_PROFILE,
        "branch_scope": branch_scope,
        "gate_profile_ref": gate_profile_ref,
        "policy_sha256": policy_sha256,
        "coverage": coverage,
        "phases": phases,
    }));
    let raw = serde_json::to_vec(&doc).expect("closed JSON manifest");
    Ok(format!("{:x}", Sha256::digest(raw)))
}
pub fn native_protects(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or_default();
    NATIVE_PROTECTED_PATHS.contains(&path)
        || NATIVE_PROTECTED_PREFIXES
            .iter()
            .any(|p| path.starts_with(p))
        || NATIVE_PROTECTED_SUBSTRINGS.iter().any(|p| path.contains(p))
        || NATIVE_PROTECTED_BASENAMES.contains(&name)
        || NATIVE_PROTECTED_NAME_PREFIXES
            .iter()
            .any(|p| name.starts_with(p))
}

#[cfg(test)]
#[path = "native_policy_test.rs"]
mod tests;
