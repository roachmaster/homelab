use serde_json::Value;
use std::collections::HashMap;

use crate::publication::ci_contract::{
    legacy_checks, scoped_branch_checks, scoped_main_checks, CiGateContract, CONTRACT_PATH,
    LEGACY_PROFILE, SCOPED_PROFILE, V2_PROTECTED_PATHS, V3_PROTECTED_PATHS, V3_PROTECTED_PREFIXES,
};
use crate::publication::ci_phases::{event_phases_for_scope, CiPhase, ALL_FEATURES, EVENT_PROFILE};

use super::evaluator::*;
use super::*;

pub(super) fn evaluate_verifier_event_phases(
    function_node: &Value,
    constants: &HashMap<String, PVal>,
    branch_scope: &str,
) -> Result<Vec<CiPhase>, String> {
    if ntype(function_node) != "FunctionDef" {
        return Err(MISMATCH.to_string());
    }
    let signature_error = || "Unsupported verifier event_phases_for_scope signature".to_string();
    if !field(function_node, "decorator_list")
        .as_array()
        .is_some_and(|decorators| decorators.is_empty())
    {
        return Err(signature_error());
    }
    let args = field(function_node, "args");
    let positional = field(args, "args").as_array().cloned().unwrap_or_default();
    if !field(args, "posonlyargs")
        .as_array()
        .is_some_and(|items| items.is_empty())
        || positional.len() != 1
        || !field(args, "vararg").is_null()
        || !field(args, "kwonlyargs")
            .as_array()
            .is_some_and(|items| items.is_empty())
        || !field(args, "kwarg").is_null()
        || !field(args, "defaults")
            .as_array()
            .is_some_and(|items| items.is_empty())
    {
        return Err(signature_error());
    }
    let param = field(&positional[0], "arg")
        .as_str()
        .unwrap_or_default()
        .to_string();
    let mut evaluator = PhaseEvaluator {
        constants,
        branch_scope,
        param,
        env: HashMap::new(),
        steps: 0,
    };
    let body = field(function_node, "body")
        .as_array()
        .cloned()
        .unwrap_or_default();
    let returned = evaluator.exec_block(&body, true)?;
    match returned {
        Some(EVal::Tuple(items)) => {
            let mut phases = Vec::new();
            for item in items {
                match item {
                    EVal::Phase(phase) => phases.push(phase),
                    _ => return Err(MISMATCH.to_string()),
                }
            }
            Ok(phases)
        }
        _ => Err(MISMATCH.to_string()),
    }
}

/// The contract form of _verify_contract_policy_parity: compare the
/// verifier's declared constants and the statically evaluated event
/// plan against the active gate contract.
pub fn verify_contract_policy_parity(
    contract: &CiGateContract,
    source: &[u8],
    port: &dyn VerifierAstPort,
) -> Result<(), String> {
    if contract.profile == forge_ci_common::native_policy::NATIVE_PROFILE {
        return verify_native_policy_descriptor(
            source,
            &forge_ci_common::native_policy::native_policy_sha256(),
        );
    }
    if std::str::from_utf8(source).is_err() {
        return Err("Installed verifier policy is unreadable".to_string());
    }
    let tree = port
        .parse(source)
        .map_err(|_| "Installed verifier policy is unreadable".to_string())?;
    let mut constants: HashMap<String, PVal> = HashMap::new();
    let mut functions: HashMap<String, Value> = HashMap::new();
    let mut classes: HashMap<String, Value> = HashMap::new();
    for statement in field(&tree, "body").as_array().cloned().unwrap_or_default() {
        match ntype(&statement) {
            "Assign" => {
                let targets = field(&statement, "targets")
                    .as_array()
                    .cloned()
                    .unwrap_or_default();
                if targets.len() == 1 && ntype(&targets[0]) == "Name" {
                    if let Ok(value) = eval_pure_constant(field(&statement, "value")) {
                        constants.insert(
                            field(&targets[0], "id")
                                .as_str()
                                .unwrap_or_default()
                                .to_string(),
                            value,
                        );
                    }
                }
            }
            "FunctionDef" => {
                functions.insert(
                    field(&statement, "name")
                        .as_str()
                        .unwrap_or_default()
                        .to_string(),
                    statement.clone(),
                );
            }
            "ClassDef" => {
                classes.insert(
                    field(&statement, "name")
                        .as_str()
                        .unwrap_or_default()
                        .to_string(),
                    statement.clone(),
                );
            }
            _ => {}
        }
    }
    let mismatch = || MISMATCH.to_string();
    let gate_fn = functions
        .get("profile_protected_gate_path")
        .ok_or_else(mismatch)?;
    let mut has_contract_path = false;
    walk_nodes(gate_fn, &mut |node| {
        if ntype(node) == "Constant" && const_str(node) == Some(CONTRACT_PATH) {
            has_contract_path = true;
        }
    });
    if contract.profile == LEGACY_PROFILE {
        if constants.get("CHECKS") == Some(&commands_pval(&legacy_checks())) && has_contract_path {
            return Ok(());
        }
        return Err(mismatch());
    }
    let mut references_v2 = false;
    walk_nodes(gate_fn, &mut |node| {
        if is_name(node, "V2_PROTECTED_PATHS") {
            references_v2 = true;
        }
    });
    let v2_matches = constants
        .get("V2_PROTECTED_PATHS")
        .and_then(pval_str_set)
        .is_some_and(|paths| paths == str_set(&V2_PROTECTED_PATHS));
    if !v2_matches || !references_v2 || !has_contract_path {
        return Err(mismatch());
    }
    if contract.profile == SCOPED_PROFILE {
        if constants.get("SCOPED_BRANCH_CHECKS") == Some(&commands_pval(&scoped_branch_checks()))
            && constants.get("SCOPED_MAIN_CHECKS") == Some(&commands_pval(&scoped_main_checks()))
        {
            return Ok(());
        }
        return Err(mismatch());
    }
    // EVENT profile.
    if constants.get("EVENT_PROFILE") != Some(&PVal::Str(EVENT_PROFILE.to_string())) {
        return Err(mismatch());
    }
    let all_features = PVal::Tuple(
        ALL_FEATURES
            .iter()
            .map(|item| PVal::Str(item.to_string()))
            .collect(),
    );
    if constants.get("ALL_FEATURES") != Some(&all_features) {
        return Err(mismatch());
    }
    if constants.get("FEATURE_VARIANTS") != Some(&variants_pval()) {
        return Err(mismatch());
    }
    let expected_gate = (
        str_set(&V3_PROTECTED_PATHS),
        str_set(&V3_PROTECTED_PREFIXES),
    );
    if extract_event_gate_policy(gate_fn, &constants) != Some(expected_gate) {
        return Err(mismatch());
    }
    verify_ci_phase_class(classes.get("CiPhase"))?;
    verify_event_checks_dispatch(functions.get("checks_for_scope"))?;
    let phase_fn = functions
        .get("event_phases_for_scope")
        .ok_or_else(mismatch)?;
    for scope in ["main", "detached", "branch/parity-check"] {
        let evaluated = evaluate_verifier_event_phases(phase_fn, &constants, scope)?;
        if evaluated != event_phases_for_scope(scope) {
            return Err(mismatch());
        }
    }
    Ok(())
}

/// verify_verifier_policy_parity with a contract object: source
/// parity first, then contract parity.
pub fn verify_verifier_policy_parity_contract(
    contract: &CiGateContract,
    source: &[u8],
    port: &dyn VerifierAstPort,
) -> Result<(), String> {
    verify_source_policy_parity(source, &contract.profile, port)?;
    verify_contract_policy_parity(contract, source, port)
}

/// Native v4 reads only a root-pinned closed JSON descriptor; it never invokes
/// a Python parser or executes candidate verifier code to establish parity.
pub fn verify_native_policy_descriptor(raw: &[u8], expected_sha256: &str) -> Result<(), String> {
    use sha2::{Digest, Sha256};
    if raw.len() > 262144 {
        return Err(MISMATCH.into());
    }
    let parsed =
        crate::publication::strict_json::strict_parse(raw).map_err(|_| MISMATCH.to_string())?;
    let expected = if expected_sha256 == forge_ci_common::native_policy::peer_policy_sha256() {
        forge_ci_common::native_policy::peer_policy_descriptor()
    } else if expected_sha256 == forge_ci_common::native_policy::cutover_policy_sha256() {
        forge_ci_common::native_policy::cutover_policy_descriptor()
    } else if expected_sha256 == forge_ci_common::native_policy::native_policy_sha256() {
        forge_ci_common::native_policy::native_policy_descriptor()
    } else {
        return Err(MISMATCH.into());
    };
    if format!("{:x}", Sha256::digest(raw)) != expected_sha256 || parsed != expected {
        return Err(MISMATCH.into());
    }
    Ok(())
}
