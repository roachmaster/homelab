//! Native v4 compares a pinned closed JSON policy without executing a parser.
//! Historical v1-v3 AST compatibility is retained separately, with test-only
//! declarations as fixtures; no Python supervisor is packaged or loaded by v4.

use serde_json::Value;
use std::collections::{HashMap, HashSet};

use crate::publication::ci_contract::{
    legacy_checks, scoped_branch_checks, scoped_main_checks, CiGateContractFactory, LEGACY_PROFILE,
    SCOPED_PROFILE, V2_PROTECTED_PATHS, V3_PROTECTED_PATHS, V3_PROTECTED_PREFIXES,
};
use crate::publication::ci_phases::{CiPhase, EVENT_PROFILE, FEATURE_VARIANTS};

pub(super) const MISMATCH: &str =
    "Installed verifier policy does not match active CI gate contract";

/// Parse Python source into its JSON AST (node objects carry a
/// `_type` field plus their ast fields; scalar constants stay
/// JSON-native, floats/bytes are tagged objects).
pub trait VerifierAstPort {
    fn parse(&self, source: &[u8]) -> Result<Value, String>;
}

pub use crate::publication::historical_ast::RustAstPort;

// ---------------------------------------------------------------------------
// AST helpers

pub(super) fn ntype(node: &Value) -> &str {
    node.get("_type")
        .and_then(|value| value.as_str())
        .unwrap_or("")
}

pub(super) fn field<'a>(node: &'a Value, name: &str) -> &'a Value {
    static NULL: Value = Value::Null;
    node.get(name).unwrap_or(&NULL)
}

pub(super) fn walk_nodes(node: &Value, visit: &mut dyn FnMut(&Value)) {
    match node {
        Value::Object(map) => {
            if map.contains_key("_type") {
                visit(node);
            }
            for value in map.values() {
                walk_nodes(value, visit);
            }
        }
        Value::Array(items) => {
            for item in items {
                walk_nodes(item, visit);
            }
        }
        _ => {}
    }
}

pub(super) fn const_str(node: &Value) -> Option<&str> {
    if ntype(node) == "Constant" {
        field(node, "value").as_str()
    } else {
        None
    }
}

pub(super) fn is_name(node: &Value, id: &str) -> bool {
    ntype(node) == "Name" && field(node, "id").as_str() == Some(id)
}

// ---------------------------------------------------------------------------
// Pure constant values (ast.literal_eval's subset)

#[derive(Debug, Clone, PartialEq)]
pub(super) enum PVal {
    Str(String),
    Int(i64),
    Float(f64),
    Bool(bool),
    None,
    Tuple(Vec<PVal>),
    List(Vec<PVal>),
    Set(Vec<PVal>),
}

pub(super) fn pval_key(value: &PVal) -> String {
    format!("{value:?}")
}

pub(super) fn make_set(mut items: Vec<PVal>) -> PVal {
    items.sort_by_key(pval_key);
    items.dedup();
    PVal::Set(items)
}

pub(super) fn literal_eval(node: &Value) -> Result<PVal, ()> {
    match ntype(node) {
        "Constant" => {
            let value = field(node, "value");
            match value {
                Value::String(text) => Ok(PVal::Str(text.clone())),
                Value::Bool(flag) => Ok(PVal::Bool(*flag)),
                Value::Null => Ok(PVal::None),
                Value::Number(number) => {
                    if let Some(int) = number.as_i64() {
                        Ok(PVal::Int(int))
                    } else if let Some(uint) = number.as_u64() {
                        Ok(PVal::Int(uint as i64))
                    } else {
                        Ok(PVal::Float(number.as_f64().ok_or(())?))
                    }
                }
                Value::Object(map) => {
                    if let Some(text) = map.get("$float").and_then(|v| v.as_str()) {
                        text.parse::<f64>().map(PVal::Float).map_err(|_| ())
                    } else {
                        Err(())
                    }
                }
                _ => Err(()),
            }
        }
        "Tuple" | "List" | "Set" => {
            let items = field(node, "elts")
                .as_array()
                .ok_or(())?
                .iter()
                .map(literal_eval)
                .collect::<Result<Vec<_>, _>>()?;
            Ok(match ntype(node) {
                "Tuple" => PVal::Tuple(items),
                "List" => PVal::List(items),
                _ => make_set(items),
            })
        }
        "UnaryOp" => {
            let operand = literal_eval(field(node, "operand"))?;
            match (ntype(field(node, "op")), operand) {
                ("USub", PVal::Int(value)) => Ok(PVal::Int(-value)),
                ("UAdd", PVal::Int(value)) => Ok(PVal::Int(value)),
                ("USub", PVal::Float(value)) => Ok(PVal::Float(-value)),
                ("UAdd", PVal::Float(value)) => Ok(PVal::Float(value)),
                _ => Err(()),
            }
        }
        _ => Err(()),
    }
}

/// work_ci_contract._eval_pure_constant: a top-level frozenset(...)
/// call unwraps to a set; anything else goes through literal_eval.
pub(super) fn eval_pure_constant(node: &Value) -> Result<PVal, ()> {
    if ntype(node) == "Call"
        && is_name(field(node, "func"), "frozenset")
        && field(node, "args")
            .as_array()
            .is_some_and(|args| args.len() == 1)
        && field(node, "keywords")
            .as_array()
            .is_some_and(|keywords| keywords.is_empty())
    {
        let value = literal_eval(&field(node, "args")[0])?;
        return match value {
            PVal::Set(items) => Ok(PVal::Set(items)),
            PVal::Tuple(items) | PVal::List(items) => Ok(make_set(items)),
            _ => Err(()),
        };
    }
    literal_eval(node)
}

pub(super) fn pval_str_set(value: &PVal) -> Option<HashSet<String>> {
    match value {
        PVal::Set(items) => {
            let mut set = HashSet::new();
            for item in items {
                match item {
                    PVal::Str(text) => {
                        set.insert(text.clone());
                    }
                    _ => return None,
                }
            }
            Some(set)
        }
        _ => None,
    }
}

pub(super) fn commands_pval(rows: &[Vec<String>]) -> PVal {
    PVal::Tuple(
        rows.iter()
            .map(|row| PVal::Tuple(row.iter().map(|item| PVal::Str(item.clone())).collect()))
            .collect(),
    )
}

// ---------------------------------------------------------------------------
// extract_verifier_policy

#[derive(Debug, Default)]
pub struct VerifierPolicy {
    pub checks: Option<Vec<Vec<String>>>,
    pub scoped_branch_checks: Option<Vec<Vec<String>>>,
    pub scoped_main_checks: Option<Vec<Vec<String>>>,
    pub v2_protected_paths: Option<HashSet<String>>,
    pub v3_protected_paths: Option<HashSet<String>>,
    pub v3_protected_prefixes: HashSet<String>,
    pub feature_variants: Option<Vec<(String, String, String, bool)>>,
}

pub(super) fn literal_str_set(node: &Value) -> Option<HashSet<String>> {
    let mut node = node;
    if ntype(node) == "Call" {
        if !is_name(field(node, "func"), "frozenset")
            || !field(node, "args")
                .as_array()
                .is_some_and(|args| args.len() == 1)
            || !field(node, "keywords")
                .as_array()
                .is_some_and(|keywords| keywords.is_empty())
        {
            return None;
        }
        node = &field(node, "args")[0];
    }
    if !matches!(ntype(node), "Set" | "Tuple" | "List") {
        return None;
    }
    let mut values = HashSet::new();
    for element in field(node, "elts").as_array()? {
        values.insert(const_str(element)?.to_string());
    }
    Some(values)
}

pub(super) fn literal_commands(node: &Value) -> Option<Vec<Vec<String>>> {
    if ntype(node) != "Tuple" {
        return None;
    }
    let mut commands = Vec::new();
    for item in field(node, "elts").as_array()? {
        if ntype(item) != "Tuple" {
            return None;
        }
        let mut argv = Vec::new();
        for token in field(item, "elts").as_array()? {
            argv.push(const_str(token)?.to_string());
        }
        commands.push(argv);
    }
    Some(commands)
}

pub(super) fn literal_feature_variants(
    node: &Value,
) -> Option<Vec<(String, String, String, bool)>> {
    if ntype(node) != "Tuple" {
        return None;
    }
    let mut variants = Vec::new();
    for item in field(node, "elts").as_array()? {
        if ntype(item) != "Tuple" {
            return None;
        }
        let elts = field(item, "elts").as_array()?;
        if elts.len() != 4 {
            return None;
        }
        let mut strings = Vec::new();
        for element in &elts[..3] {
            strings.push(const_str(element)?.to_string());
        }
        let lint = match field(&elts[3], "value") {
            Value::Bool(flag) if ntype(&elts[3]) == "Constant" => *flag,
            _ => return None,
        };
        variants.push((
            strings[0].clone(),
            strings[1].clone(),
            strings[2].clone(),
            lint,
        ));
    }
    Some(variants)
}

/// Parse installed verifier policy declarations without executing
/// verifier code.
pub fn extract_verifier_policy(
    source: &[u8],
    port: &dyn VerifierAstPort,
) -> Result<VerifierPolicy, String> {
    if std::str::from_utf8(source).is_err() {
        return Err("Installed verifier source is not valid UTF-8 Python".to_string());
    }
    let tree = port
        .parse(source)
        .map_err(|_| "Installed verifier source is not valid UTF-8 Python".to_string())?;
    let mut policy = VerifierPolicy::default();
    let body = field(&tree, "body").as_array().cloned().unwrap_or_default();
    for statement in &body {
        if ntype(statement) == "Assign"
            && field(statement, "targets")
                .as_array()
                .is_some_and(|targets| targets.len() == 1)
            && ntype(&field(statement, "targets")[0]) == "Name"
        {
            let name = field(&field(statement, "targets")[0], "id")
                .as_str()
                .unwrap_or_default();
            let value = field(statement, "value");
            match name {
                "CHECKS" => policy.checks = literal_commands(value),
                "SCOPED_BRANCH_CHECKS" => policy.scoped_branch_checks = literal_commands(value),
                "SCOPED_MAIN_CHECKS" => policy.scoped_main_checks = literal_commands(value),
                "V2_PROTECTED_PATHS" => policy.v2_protected_paths = literal_str_set(value),
                "V3_PROTECTED_PATHS" => policy.v3_protected_paths = literal_str_set(value),
                "FEATURE_VARIANTS" => policy.feature_variants = literal_feature_variants(value),
                _ => {}
            }
        } else if ntype(statement) == "FunctionDef"
            && field(statement, "name").as_str() == Some("profile_protected_gate_path")
        {
            let mut prefixes = HashSet::new();
            let mut extracted_paths: Vec<HashSet<String>> = Vec::new();
            walk_nodes(statement, &mut |node| {
                if ntype(node) == "Compare"
                    && is_name(field(node, "left"), "path")
                    && field(node, "ops")
                        .as_array()
                        .is_some_and(|ops| ops.len() == 1 && ntype(&ops[0]) == "In")
                    && field(node, "comparators")
                        .as_array()
                        .is_some_and(|comparators| comparators.len() == 1)
                {
                    if let Some(extracted) = literal_str_set(&field(node, "comparators")[0]) {
                        extracted_paths.push(extracted);
                    }
                } else if ntype(node) == "Call"
                    && ntype(field(node, "func")) == "Attribute"
                    && is_name(field(field(node, "func"), "value"), "path")
                    && field(field(node, "func"), "attr").as_str() == Some("startswith")
                    && field(node, "args")
                        .as_array()
                        .is_some_and(|args| args.len() == 1)
                    && field(node, "keywords")
                        .as_array()
                        .is_some_and(|keywords| keywords.is_empty())
                {
                    let arg = &field(node, "args")[0];
                    if let Some(text) = const_str(arg) {
                        prefixes.insert(text.to_string());
                    } else if let Some(extracted) = literal_str_set(arg) {
                        prefixes.extend(extracted);
                    }
                }
            });
            // Python assigns the first extracted path set only while
            // the policy slot is still empty, in walk order.
            for extracted in extracted_paths {
                if policy.v3_protected_paths.is_none() {
                    policy.v3_protected_paths = Some(extracted);
                    break;
                }
            }
            policy.v3_protected_prefixes = prefixes;
        }
    }
    Ok(policy)
}

pub(super) fn describe_set_drift(
    label: &str,
    expected: &HashSet<String>,
    actual: Option<&HashSet<String>>,
) -> Vec<String> {
    let Some(actual) = actual else {
        return vec![format!("missing {label} declaration")];
    };
    if actual == expected {
        return Vec::new();
    }
    let mut parts = Vec::new();
    let mut missing: Vec<&String> = expected.difference(actual).collect();
    missing.sort();
    let mut extra: Vec<&String> = actual.difference(expected).collect();
    extra.sort();
    if !missing.is_empty() {
        let joined = missing
            .iter()
            .take(8)
            .map(|item| item.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        parts.push(format!(
            "missing {label}: {joined}{}",
            if missing.len() > 8 { " ..." } else { "" }
        ));
    }
    if !extra.is_empty() {
        let joined = extra
            .iter()
            .take(8)
            .map(|item| item.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        parts.push(format!(
            "extra {label}: {joined}{}",
            if extra.len() > 8 { " ..." } else { "" }
        ));
    }
    parts
}

pub(super) fn str_set(items: &[&str]) -> HashSet<String> {
    items.iter().map(|item| item.to_string()).collect()
}

/// Fail fast when installed verifier policy disagrees with the
/// runner contract (the source form of
/// verify_verifier_policy_parity).
pub fn verify_source_policy_parity(
    source: &[u8],
    profile: &str,
    port: &dyn VerifierAstPort,
) -> Result<(), String> {
    let contract = CiGateContractFactory::new(profile)?.create();
    if profile == forge_ci_common::native_policy::NATIVE_PROFILE {
        return verify_native_policy_descriptor(
            source,
            &forge_ci_common::native_policy::native_policy_sha256(),
        );
    }
    let policy = extract_verifier_policy(source, port)?;
    let mut mismatches: Vec<String> = Vec::new();
    if contract.profile == LEGACY_PROFILE && policy.checks != Some(legacy_checks()) {
        mismatches.push("legacy CHECKS differ".to_string());
    }
    if contract.profile == SCOPED_PROFILE || contract.profile == EVENT_PROFILE {
        mismatches.extend(describe_set_drift(
            "V2 protected paths",
            &str_set(&V2_PROTECTED_PATHS),
            policy.v2_protected_paths.as_ref(),
        ));
    }
    if contract.profile == SCOPED_PROFILE {
        if policy.scoped_branch_checks != Some(scoped_branch_checks()) {
            mismatches.push("SCOPED_BRANCH_CHECKS differ".to_string());
        }
        if policy.scoped_main_checks != Some(scoped_main_checks()) {
            mismatches.push("SCOPED_MAIN_CHECKS differ".to_string());
        }
    }
    if contract.profile == EVENT_PROFILE {
        mismatches.extend(describe_set_drift(
            "V3 protected paths",
            &str_set(&V3_PROTECTED_PATHS),
            policy.v3_protected_paths.as_ref(),
        ));
        mismatches.extend(describe_set_drift(
            "V3 protected prefixes",
            &str_set(&V3_PROTECTED_PREFIXES),
            Some(&policy.v3_protected_prefixes),
        ));
        let expected: Vec<(String, String, String, bool)> = FEATURE_VARIANTS
            .iter()
            .map(|(a, b, c, d)| (a.to_string(), b.to_string(), c.to_string(), *d))
            .collect();
        if policy.feature_variants != Some(expected) {
            mismatches.push("v3 FEATURE_VARIANTS differ".to_string());
        }
    }
    if mismatches.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "Runner/verifier policy skew for {}: {}. Re-run src/resources/deploy/mission-control/jenkins/setup-ci.py --native-only --execute --verification-profile {}.",
            contract.profile,
            mismatches.join("; "),
            contract.profile
        ))
    }
}

// ---------------------------------------------------------------------------
// _verify_contract_policy_parity

pub(super) fn variants_pval() -> PVal {
    PVal::Tuple(
        FEATURE_VARIANTS
            .iter()
            .map(|(a, b, c, d)| {
                PVal::Tuple(vec![
                    PVal::Str(a.to_string()),
                    PVal::Str(b.to_string()),
                    PVal::Str(c.to_string()),
                    PVal::Bool(*d),
                ])
            })
            .collect(),
    )
}

pub(super) fn is_event_profile_guard(node: &Value) -> bool {
    if ntype(node) != "Compare"
        || !field(node, "ops")
            .as_array()
            .is_some_and(|ops| ops.len() == 1 && ntype(&ops[0]) == "Eq")
        || !field(node, "comparators")
            .as_array()
            .is_some_and(|comparators| comparators.len() == 1)
    {
        return false;
    }
    let left = field(node, "left");
    let right = &field(node, "comparators")[0];
    let is_event =
        |side: &Value| is_name(side, "EVENT_PROFILE") || const_str(side) == Some(EVENT_PROFILE);
    (is_name(left, "profile") && is_event(right)) || (is_name(right, "profile") && is_event(left))
}

pub(super) fn extract_event_gate_policy(
    gate_fn: &Value,
    constants: &HashMap<String, PVal>,
) -> Option<(HashSet<String>, HashSet<String>)> {
    let mut paths: HashSet<String> = HashSet::new();
    let mut prefixes: HashSet<String> = HashSet::new();
    let mut found = false;
    let mut boolops: Vec<Value> = Vec::new();
    walk_nodes(gate_fn, &mut |node| {
        if ntype(node) == "BoolOp" && ntype(field(node, "op")) == "And" {
            boolops.push(node.clone());
        }
    });
    for boolop in &boolops {
        let has_guard = field(boolop, "values").as_array().is_some_and(|values| {
            values.iter().any(|value| {
                let mut guard = false;
                walk_nodes(value, &mut |part| {
                    if is_event_profile_guard(part) {
                        guard = true;
                    }
                });
                guard
            })
        });
        if !has_guard {
            continue;
        }
        found = true;
        let mut compares: Vec<Value> = Vec::new();
        let mut calls: Vec<Value> = Vec::new();
        walk_nodes(boolop, &mut |node| {
            if ntype(node) == "Compare" {
                compares.push(node.clone());
            } else if ntype(node) == "Call" {
                calls.push(node.clone());
            }
        });
        for compare in &compares {
            if !is_name(field(compare, "left"), "path")
                || !field(compare, "ops")
                    .as_array()
                    .is_some_and(|ops| ops.len() == 1 && ntype(&ops[0]) == "In")
                || !field(compare, "comparators")
                    .as_array()
                    .is_some_and(|comparators| comparators.len() == 1)
            {
                continue;
            }
            let rhs = &field(compare, "comparators")[0];
            let resolved = if is_name(rhs, "V3_PROTECTED_PATHS") {
                constants.get("V3_PROTECTED_PATHS").and_then(pval_str_set)
            } else {
                eval_pure_constant(rhs)
                    .ok()
                    .and_then(|value| pval_str_set(&value))
            };
            paths.extend(resolved?);
        }
        for call in &calls {
            if ntype(field(call, "func")) == "Attribute"
                && is_name(field(field(call, "func"), "value"), "path")
                && field(field(call, "func"), "attr").as_str() == Some("startswith")
                && field(call, "args")
                    .as_array()
                    .is_some_and(|args| args.len() == 1)
            {
                if let Some(text) = const_str(&field(call, "args")[0]) {
                    prefixes.insert(text.to_string());
                }
            }
        }
    }
    if found {
        Some((paths, prefixes))
    } else {
        None
    }
}

pub(super) fn verify_ci_phase_class(class_node: Option<&Value>) -> Result<(), String> {
    let mismatch = || MISMATCH.to_string();
    let class_node = class_node.ok_or_else(mismatch)?;
    if ntype(class_node) != "ClassDef"
        || !field(class_node, "bases")
            .as_array()
            .is_some_and(|bases| bases.is_empty())
        || !field(class_node, "keywords")
            .as_array()
            .is_some_and(|keywords| keywords.is_empty())
    {
        return Err(mismatch());
    }
    let decorators = field(class_node, "decorator_list")
        .as_array()
        .ok_or_else(mismatch)?;
    if decorators.len() != 1 {
        return Err(mismatch());
    }
    let decorator = &decorators[0];
    if ntype(decorator) != "Call"
        || !is_name(field(decorator, "func"), "dataclass")
        || !field(decorator, "args")
            .as_array()
            .is_some_and(|args| args.is_empty())
    {
        return Err(mismatch());
    }
    let keywords = field(decorator, "keywords")
        .as_array()
        .ok_or_else(mismatch)?;
    if keywords.len() != 1
        || field(&keywords[0], "arg").as_str() != Some("frozen")
        || !(ntype(field(&keywords[0], "value")) == "Constant"
            && field(field(&keywords[0], "value"), "value") == &Value::Bool(true))
    {
        return Err(mismatch());
    }
    let body = field(class_node, "body").as_array().ok_or_else(mismatch)?;
    let mut fields: Vec<(String, bool, Option<PVal>)> = Vec::new();
    for (index, statement) in body.iter().enumerate() {
        if index == 0
            && ntype(statement) == "Expr"
            && const_str(field(statement, "value")).is_some()
        {
            continue;
        }
        if ntype(statement) != "AnnAssign"
            || ntype(field(statement, "target")) != "Name"
            || field(statement, "simple").as_i64() != Some(1)
        {
            return Err(mismatch());
        }
        let name = field(field(statement, "target"), "id")
            .as_str()
            .ok_or_else(mismatch)?
            .to_string();
        let value = field(statement, "value");
        if value.is_null() {
            fields.push((name, false, None));
        } else {
            let parsed = eval_pure_constant(value).map_err(|_| mismatch())?;
            fields.push((name, true, Some(parsed)));
        }
    }
    let expected: Vec<(String, bool, Option<PVal>)> = vec![
        ("phase_id".to_string(), false, None),
        ("kind".to_string(), false, None),
        ("argv".to_string(), false, None),
        (
            "logical_gate".to_string(),
            true,
            Some(PVal::Str("check".to_string())),
        ),
    ];
    if fields == expected {
        Ok(())
    } else {
        Err(mismatch())
    }
}

pub(super) fn verify_event_checks_dispatch(function_node: Option<&Value>) -> Result<(), String> {
    let mismatch = || MISMATCH.to_string();
    let function_node = function_node.ok_or_else(mismatch)?;
    let mut ifs: Vec<Value> = Vec::new();
    walk_nodes(function_node, &mut |node| {
        if ntype(node) == "If" {
            ifs.push(node.clone());
        }
    });
    for statement in &ifs {
        let mut guarded = false;
        walk_nodes(field(statement, "test"), &mut |part| {
            if is_event_profile_guard(part) {
                guarded = true;
            }
        });
        if !guarded {
            continue;
        }
        let mut calls_event = false;
        walk_nodes(statement, &mut |part| {
            if ntype(part) == "Call" && is_name(field(part, "func"), "event_phases_for_scope") {
                calls_event = true;
            }
        });
        if calls_event {
            return Ok(());
        }
    }
    Err(mismatch())
}

// ---------------------------------------------------------------------------
// The bounded static evaluator for event_phases_for_scope

#[derive(Debug, Clone, PartialEq)]
pub(super) enum EVal {
    Str(String),
    Int(i64),
    Float(f64),
    Bool(bool),
    None,
    Tuple(Vec<EVal>),
    List(Vec<EVal>),
    Set(Vec<EVal>),
    Phase(CiPhase),
}

pub(super) fn eval_from_pval(value: &PVal) -> EVal {
    match value {
        PVal::Str(text) => EVal::Str(text.clone()),
        PVal::Int(int) => EVal::Int(*int),
        PVal::Float(float) => EVal::Float(*float),
        PVal::Bool(flag) => EVal::Bool(*flag),
        PVal::None => EVal::None,
        PVal::Tuple(items) => EVal::Tuple(items.iter().map(eval_from_pval).collect()),
        PVal::List(items) => EVal::List(items.iter().map(eval_from_pval).collect()),
        PVal::Set(items) => EVal::Set(items.iter().map(eval_from_pval).collect()),
    }
}

mod contract;
mod evaluator;

pub use contract::{
    verify_contract_policy_parity, verify_native_policy_descriptor,
    verify_verifier_policy_parity_contract,
};

#[cfg(test)]
mod tests;

#[cfg(test)]
mod native_v4_tests;

#[cfg(test)]
mod evaluator_batch7d_tests;
