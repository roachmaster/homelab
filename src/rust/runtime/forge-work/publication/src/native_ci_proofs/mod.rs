//! Filesystem proof providers for the native CI recoveries
//! (work_native_ci_postfix_proof.py,
//! work_native_ci_postfix_pass.py and the stopped-context
//! proof in work_native_ci_reprepare.py).
//!
//! Read-only, operator-selected evidence over the
//! publication worker's native-ci state, the root-owned
//! results tree and the deployed verifier helpers. The
//! verifier policy functions are never executed: the
//! CPython AST port (verifier_parity) parses them and a
//! bounded evaluator interprets the two gate predicates
//! over the extracted trees.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use crate::canonical::{canonical_json, sha256_hex};
use crate::WorkError;
use serde_json::{json, Value};

use crate::publication::ci_contract::{CiGateContractFactory, SCOPED_PROFILE};
use crate::publication::ci_phases::EVENT_PROFILE;
use crate::publication::durable_files::read_private;
use crate::publication::publication_clients::{CommandExecutor, ProcessCommandExecutor};
use crate::publication::strict_json::strict_parse;
use crate::publication::verifier_parity::VerifierAstPort;

pub const OLD_HELPER: &str = "80d0edca103852fca1474245516f2cc56894ebe94857bd5af6d9dd70bd92927d";
pub const M38_PATHS: [&str; 2] = [
    "src/resources/deploy/mission-control/agent-runner/work_external_plan_override.py",
    "src/resources/deploy/mission-control/sql/migrations/0038_external_plan_approve_override.sql",
];
pub(super) const NATIVE_VERSION: &str = "forge-native-jenkins-v3";

pub(super) fn store(message: &str) -> WorkError {
    WorkError::store(message)
}

pub(super) fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value.get(key).and_then(Value::as_str).unwrap_or("")
}

pub(super) fn present(value: &Value, key: &str) -> bool {
    value.get(key).is_some_and(|item| !item.is_null())
}

pub(super) fn strict(raw: &[u8]) -> Result<Value, WorkError> {
    strict_parse(raw).map_err(|_| store("Invalid strict JSON document"))
}

pub(super) fn sha256_of(raw: &[u8]) -> String {
    sha256_hex(raw)
}

/// _root_read: every ancestor directory must be root-owned
/// and not group/world-writable before the private read.
pub fn root_read(path: &Path, maximum: usize) -> Result<Vec<u8>, WorkError> {
    use std::os::unix::fs::MetadataExt;
    for parent in path.ancestors().skip(1) {
        let info =
            std::fs::symlink_metadata(parent).map_err(|_| store("Mutable deployment scope"))?;
        if !info.is_dir() || info.uid() != 0 || info.mode() & 0o022 != 0 {
            return Err(store("Mutable deployment scope"));
        }
    }
    read_private(path, maximum, Some(0)).map_err(WorkError::store)
}

pub(super) fn root_read_default(path: &Path) -> Result<Vec<u8>, WorkError> {
    root_read(path, 2 * 1024 * 1024)
}

// ---------------------------------------------------------------------------
// Verifier helper analysis (_helper) + the bounded gate evaluator

pub(super) fn ntype(node: &Value) -> &str {
    node.get("_type").and_then(Value::as_str).unwrap_or("")
}

pub(super) fn fld<'a>(node: &'a Value, name: &str) -> &'a Value {
    static NULL: Value = Value::Null;
    node.get(name).unwrap_or(&NULL)
}

pub(super) fn const_str(node: &Value) -> Option<&str> {
    if ntype(node) == "Constant" {
        node.get("value").and_then(Value::as_str)
    } else {
        None
    }
}

fn policy_profile(name: &str) -> Option<&'static str> {
    match name {
        "EVENT_PROFILE" => Some(EVENT_PROFILE),
        "SCOPED_PROFILE" => Some(SCOPED_PROFILE),
        _ => None,
    }
}

pub(super) fn literal_str_set(node: &Value) -> Option<HashSet<String>> {
    let mut node = node;
    if ntype(node) == "Call" {
        let func = fld(node, "func");
        if ntype(func) != "Name" || fld(func, "id").as_str() != Some("frozenset") {
            return None;
        }
        let args = fld(node, "args").as_array()?;
        if args.len() != 1 {
            return None;
        }
        node = &args[0];
    }
    if !matches!(ntype(node), "Set" | "Tuple" | "List") {
        return None;
    }
    let mut values = HashSet::new();
    for element in fld(node, "elts").as_array()? {
        values.insert(const_str(element)?.to_string());
    }
    Some(values)
}

pub(super) fn is_name(node: &Value, id: &str) -> bool {
    ntype(node) == "Name" && fld(node, "id").as_str() == Some(id)
}

/// The two extracted gate predicates plus the V2 path set,
/// evaluated without executing verifier code.
pub(super) struct GatePolicy {
    pub(super) functions: HashMap<String, Value>,
    v2_paths: HashSet<String>,
}

#[derive(Clone)]
pub(super) enum AstVal {
    Bool(bool),
    Str(String),
    StrSet(HashSet<String>),
    StrList(Vec<String>),
}

impl GatePolicy {
    pub(super) fn profile_protects(&self, path: &str, profile: &str) -> Result<bool, WorkError> {
        match self.call(
            "profile_protected_gate_path",
            vec![
                AstVal::Str(path.to_string()),
                AstVal::Str(profile.to_string()),
            ],
        )? {
            AstVal::Bool(flag) => Ok(flag),
            _ => Err(store("Verifier gate predicate did not return a boolean")),
        }
    }

    pub(super) fn call(&self, name: &str, args: Vec<AstVal>) -> Result<AstVal, WorkError> {
        let definition = self
            .functions
            .get(name)
            .ok_or_else(|| store("Verifier gate predicate missing"))?;
        let params = fld(fld(definition, "args"), "args");
        let mut env: HashMap<String, AstVal> = HashMap::new();
        for (param, value) in params
            .as_array()
            .map(|a| a.as_slice())
            .unwrap_or(&[])
            .iter()
            .zip(args)
        {
            env.insert(fld(param, "arg").as_str().unwrap_or("").to_string(), value);
        }
        for statement in fld(definition, "body")
            .as_array()
            .map(|a| a.as_slice())
            .unwrap_or(&[])
        {
            match ntype(statement) {
                "Assign" => {
                    let value = self.eval(fld(statement, "value"), &env)?;
                    let targets = fld(statement, "targets");
                    if let Some(target) = targets.as_array().and_then(|t| t.first()) {
                        if ntype(target) == "Name" {
                            env.insert(fld(target, "id").as_str().unwrap_or("").to_string(), value);
                        }
                    }
                }
                "Return" => return self.eval(fld(statement, "value"), &env),
                _ => return Err(store("Unsupported verifier policy statement")),
            }
        }
        Err(store("Verifier gate predicate did not return"))
    }

    pub(super) fn eval(
        &self,
        node: &Value,
        env: &HashMap<String, AstVal>,
    ) -> Result<AstVal, WorkError> {
        match ntype(node) {
            "Constant" => match &node["value"] {
                Value::String(text) => Ok(AstVal::Str(text.clone())),
                Value::Bool(flag) => Ok(AstVal::Bool(*flag)),
                _ => Err(store("Unsupported verifier policy constant")),
            },
            "Name" => {
                let id = fld(node, "id").as_str().unwrap_or("");
                match id {
                    "V2_PROTECTED_PATHS" => Ok(AstVal::StrSet(self.v2_paths.clone())),
                    _ => policy_profile(id)
                        .map(|profile| AstVal::Str(profile.to_string()))
                        .or_else(|| env.get(id).cloned())
                        .ok_or_else(|| store("Unbound verifier policy name")),
                }
            }
            "Set" => {
                let mut values = HashSet::new();
                for element in fld(node, "elts")
                    .as_array()
                    .map(|a| a.as_slice())
                    .unwrap_or(&[])
                {
                    let member = match ntype(element) {
                        "Name" => policy_profile(text(element, "id")),
                        _ => const_str(element),
                    };
                    values.insert(
                        member
                            .ok_or_else(|| store("Unsupported verifier policy set"))?
                            .to_string(),
                    );
                }
                Ok(AstVal::StrSet(values))
            }
            "BoolOp" => {
                let op = ntype(fld(node, "op"));
                let mut result = op == "And";
                for value in fld(node, "values")
                    .as_array()
                    .map(|a| a.as_slice())
                    .unwrap_or(&[])
                {
                    let AstVal::Bool(flag) = self.eval(value, env)? else {
                        return Err(store("Verifier policy operand is not boolean"));
                    };
                    match op {
                        "Or" => result = result || flag,
                        "And" => result = result && flag,
                        _ => return Err(store("Unsupported verifier policy operator")),
                    }
                }
                Ok(AstVal::Bool(result))
            }
            "Compare" => {
                let ops = fld(node, "ops");
                let comparators = fld(node, "comparators");
                let (Some(op), Some(right)) = (
                    ops.as_array().and_then(|a| a.first()),
                    comparators.as_array().and_then(|a| a.first()),
                ) else {
                    return Err(store("Unsupported verifier policy comparison"));
                };
                let left = self.eval(fld(node, "left"), env)?;
                let right = self.eval(right, env)?;
                let outcome = match (ntype(op), &left, &right) {
                    ("Eq", AstVal::Str(a), AstVal::Str(b)) => a == b,
                    ("Eq", AstVal::Bool(a), AstVal::Bool(b)) => a == b,
                    ("In", AstVal::Str(a), AstVal::Str(b)) => b.contains(a.as_str()),
                    ("In", AstVal::Str(a), AstVal::StrSet(set)) => set.contains(a),
                    ("NotIn", AstVal::Str(a), AstVal::Str(b)) => !b.contains(a.as_str()),
                    ("NotIn", AstVal::Str(a), AstVal::StrSet(set)) => !set.contains(a),
                    _ => return Err(store("Unsupported verifier policy comparison")),
                };
                Ok(AstVal::Bool(outcome))
            }
            "Call" => {
                let func = fld(node, "func");
                let args = fld(node, "args");
                let args = args.as_array().map(|a| a.as_slice()).unwrap_or(&[]);
                if ntype(func) == "Name" {
                    if is_name(func, "protected_gate_path") && args.len() == 1 {
                        let arg = self.eval(&args[0], env)?;
                        return self.call("protected_gate_path", vec![arg]);
                    }
                    return Err(store("Unsupported verifier policy call"));
                }
                if ntype(func) == "Attribute" {
                    let base = self.eval(fld(func, "value"), env)?;
                    let attr = fld(func, "attr").as_str().unwrap_or("");
                    let AstVal::Str(base) = base else {
                        return Err(store("Verifier policy method on a non-string"));
                    };
                    match attr {
                        "startswith" if args.len() == 1 => {
                            let AstVal::Str(prefix) = self.eval(&args[0], env)? else {
                                return Err(store("Verifier policy startswith argument"));
                            };
                            Ok(AstVal::Bool(base.starts_with(&prefix)))
                        }
                        "rsplit" if args.len() == 2 => {
                            let AstVal::Str(sep) = self.eval(&args[0], env)? else {
                                return Err(store("Verifier policy rsplit separator"));
                            };
                            let maxsplit = fld(&args[1], "value").as_i64().unwrap_or(0);
                            if sep.is_empty() || maxsplit < 0 {
                                return Err(store("Verifier policy rsplit bound"));
                            }
                            let mut parts: Vec<String> = base
                                .rsplitn((maxsplit + 1) as usize, sep.as_str())
                                .map(|part| part.to_string())
                                .collect();
                            parts.reverse();
                            Ok(AstVal::StrList(parts))
                        }
                        _ => Err(store("Unsupported verifier policy method")),
                    }
                } else {
                    Err(store("Unsupported verifier policy call"))
                }
            }
            "Subscript" => {
                let AstVal::StrList(parts) = self.eval(fld(node, "value"), env)? else {
                    return Err(store("Verifier policy subscript of a non-list"));
                };
                let slice = fld(node, "slice");
                let operand = fld(slice, "operand");
                let index = match ntype(slice) {
                    "Constant" => fld(slice, "value").as_i64(),
                    "UnaryOp"
                        if ntype(fld(slice, "op")) == "USub" && ntype(operand) == "Constant" =>
                    {
                        fld(operand, "value").as_i64().and_then(i64::checked_neg)
                    }
                    _ => None,
                }
                .ok_or_else(|| store("Verifier policy subscript index"))?;
                let resolved = if index < 0 {
                    parts.len() as i64 + index
                } else {
                    index
                };
                parts
                    .get(resolved as usize)
                    .map(|part| AstVal::Str(part.clone()))
                    .ok_or_else(|| store("Verifier policy subscript out of range"))
            }
            _ => Err(store("Unsupported verifier policy expression")),
        }
    }
}

/// _helper: the CONFIG path, the normalized module tree
/// (the CONFIG literal replaced, as ast.dump equality) and
/// the gate policy of one verifier source.
pub(super) struct HelperAnalysis {
    pub(super) config_path: PathBuf,
    pub(super) normalized: Value,
    pub(super) policy: GatePolicy,
}

pub(super) fn analyze_helper(
    raw: &[u8],
    port: &dyn VerifierAstPort,
) -> Result<HelperAnalysis, WorkError> {
    let mut tree = port.parse(raw).map_err(WorkError::store)?;
    let mut config: Option<PathBuf> = None;
    let mut functions: HashMap<String, Value> = HashMap::new();
    let mut v2_paths: HashSet<String> = HashSet::new();
    let body = tree
        .get_mut("body")
        .and_then(Value::as_array_mut)
        .ok_or_else(|| store("Unexpected verifier module"))?;
    for node in body.iter_mut() {
        let targets = fld(node, "targets").clone();
        let target_names: Vec<&str> = targets
            .as_array()
            .map(|items| {
                items
                    .iter()
                    .filter(|target| ntype(target) == "Name")
                    .filter_map(|target| fld(target, "id").as_str())
                    .collect()
            })
            .unwrap_or_default();
        if ntype(node) == "Assign" && target_names.contains(&"CONFIG") {
            if config.is_some() {
                return Err(store("Unexpected immutable verifier selector"));
            }
            let value = fld(node, "value");
            let args = fld(value, "args");
            if ntype(value) != "Call"
                || !is_name(fld(value, "func"), "Path")
                || args.as_array().map(|a| a.len()) != Some(1)
            {
                return Err(store("Unexpected immutable verifier selector"));
            }
            let literal = const_str(&args[0])
                .ok_or_else(|| store("Unexpected immutable verifier selector"))?;
            config = Some(PathBuf::from(literal));
            if let Some(args) = node
                .get_mut("value")
                .and_then(|value| value.get_mut("args"))
                .and_then(Value::as_array_mut)
            {
                args[0] = json!({
                    "_type": "Constant",
                    "value": "/etc/forge-ci/pipeline.json",
                    "kind": Value::Null,
                });
            }
        }
        if ntype(node) == "FunctionDef" {
            let name = fld(node, "name").as_str().unwrap_or("");
            if name == "protected_gate_path" || name == "profile_protected_gate_path" {
                functions.insert(name.to_string(), node.clone());
            }
        }
        if ntype(node) == "Assign" && target_names.contains(&"V2_PROTECTED_PATHS") {
            let value = fld(node, "value");
            let args = fld(value, "args");
            if ntype(value) != "Call" || args.as_array().map(|a| a.len()) != Some(1) {
                return Err(store("Unexpected verifier V2 policy"));
            }
            v2_paths =
                literal_str_set(&args[0]).ok_or_else(|| store("Unexpected verifier V2 policy"))?;
        }
    }
    let config = config.ok_or_else(|| store("Incomplete verifier policy proof"))?;
    if !config.is_absolute()
        || config
            .components()
            .any(|part| part == std::path::Component::ParentDir)
        || functions.len() != 2
    {
        return Err(store("Incomplete verifier policy proof"));
    }
    Ok(HelperAnalysis {
        config_path: config,
        normalized: tree,
        policy: GatePolicy {
            functions,
            v2_paths,
        },
    })
}

/// _gate: the v3 gate manifest over a protected-file map.
pub(super) fn gate_manifest_for(
    files: &BTreeMap<String, Value>,
    helper_sha: &str,
    scope: &str,
) -> Result<String, WorkError> {
    let plan = CiGateContractFactory::new(EVENT_PROFILE)
        .map_err(WorkError::store)?
        .create()
        .plan(scope)
        .map_err(WorkError::store)?;
    let files_value = Value::Object(
        files
            .iter()
            .map(|(path, entry)| (path.clone(), entry.clone()))
            .collect(),
    );
    let document = json!({
        "version": 3,
        "provider": "jenkins",
        "profile": EVENT_PROFILE,
        "checks": plan.checks,
        "verifier_sha256": helper_sha,
        "source_gate_sha256": sha256_of(canonical_json(&files_value).as_bytes()),
        "branch_scope": scope,
        "phase_plan": plan.phases.iter().map(|phase| json!({
            "phase_id": phase.phase_id,
            "kind": phase.kind,
            "argv": phase.argv,
            "logical_gate": phase.logical_gate,
        })).collect::<Vec<_>>(),
    });
    Ok(sha256_of(canonical_json(&document).as_bytes()))
}

// ---------------------------------------------------------------------------
// ActivePublicationSelector

/// Selects the running publication worker's own immutable
/// runtime module (and re-verifies the worker identity on
/// close, Python's context-manager exit check).
pub struct ActivePublicationSelector {
    pub(super) execute: std::cell::RefCell<ProcessCommandExecutor>,
}

pub struct ActivePublicationGuard<'a> {
    pub(super) selector: &'a ActivePublicationSelector,
    pub(super) pid: i64,
    pub module: PathBuf,
}

impl Default for ActivePublicationSelector {
    fn default() -> Self {
        Self::new()
    }
}

impl ActivePublicationSelector {
    pub fn new() -> Self {
        Self {
            execute: std::cell::RefCell::new(ProcessCommandExecutor::default()),
        }
    }

    pub(super) fn pid(&self) -> Result<i64, WorkError> {
        let argv: Vec<String> = [
            "/usr/bin/systemctl",
            "show",
            "forge-publication-worker.service",
            "--property=MainPID",
            "--value",
        ]
        .iter()
        .map(|item| item.to_string())
        .collect();
        let env = vec![("PATH".to_string(), "/usr/bin:/bin".to_string())];
        let raw = self
            .execute
            .borrow_mut()
            .execute(&argv, &env, None, None, 5.0)
            .map_err(|error| WorkError::store(error.to_string()))?;
        let value = String::from_utf8_lossy(&raw).trim().to_string();
        let pid: i64 = value
            .parse()
            .map_err(|_| store("Publication worker is not active"))?;
        if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) || pid < 2 {
            return Err(store("Publication worker is not active"));
        }
        Ok(pid)
    }

    pub fn acquire(
        &self,
        publication_path: &Path,
        account_uid: u32,
    ) -> Result<ActivePublicationGuard<'_>, WorkError> {
        use std::os::unix::fs::MetadataExt;
        let pid = self.pid()?;
        let directory = PathBuf::from("/proc").join(pid.to_string());
        let info = std::fs::metadata(&directory)
            .map_err(|_| store("Publication worker account changed"))?;
        if info.uid() != account_uid {
            return Err(store("Publication worker account changed"));
        }
        let argv = std::fs::read(directory.join("cmdline"))
            .map_err(|_| store("Publication command changed"))?;
        if argv.len() > 8192 {
            return Err(store("Oversized publication command"));
        }
        let trimmed: &[u8] = {
            let mut end = argv.len();
            while end > 0 && argv[end - 1] == 0 {
                end -= 1;
            }
            &argv[..end]
        };
        let parts: Vec<&[u8]> = if trimmed.is_empty() {
            Vec::new()
        } else {
            trimmed.split(|byte| *byte == 0).collect()
        };
        if parts.len() != 3 || parts[0] != b"/usr/bin/python3" || parts[1] != b"-B" {
            return Err(store("Publication executable changed"));
        }
        let module = PathBuf::from(
            String::from_utf8(parts[2].to_vec())
                .map_err(|_| store("Publication executable changed"))?,
        );
        let ancestors: Vec<&Path> = module.ancestors().collect();
        if ancestors.len() <= 5
            || ancestors[5].parent() != Some(Path::new("/opt/homelab-forge/releases"))
            || module
                != ancestors[5].join(
                    "source/src/resources/deploy/mission-control/agent-runner/work_publication.py",
                )
        {
            return Err(store("Publication runtime is not immutable"));
        }
        let _ = root_read_default(&module)?;
        let environ = std::fs::read(directory.join("environ"))
            .map_err(|_| store("Publication environment changed"))?;
        if environ.len() > 65536 {
            return Err(store("Oversized publication environment"));
        }
        let selected: Vec<&[u8]> = environ
            .split(|byte| *byte == 0)
            .filter(|entry| entry.starts_with(b"FORGE_PUBLICATION_CONFIG="))
            .map(|entry| &entry[b"FORGE_PUBLICATION_CONFIG=".len()..])
            .collect();
        if selected.len() != 1 || selected[0] != publication_path.as_os_str().as_encoded_bytes() {
            return Err(store("Publication config is not the active selector"));
        }
        Ok(ActivePublicationGuard {
            selector: self,
            pid,
            module,
        })
    }
}

impl ActivePublicationGuard<'_> {
    /// The exit check: the worker identity must not have
    /// changed during the proof.
    pub fn close(self) -> Result<PathBuf, WorkError> {
        if self.selector.pid()? != self.pid {
            return Err(store("Publication selector changed during proof"));
        }
        Ok(self.module.clone())
    }
}

mod pass_proof;
mod postfix_proof;
mod stopped_proof;

pub use pass_proof::{
    NativePostfixPassConfig, NativePostfixPassProof, PassProofRead, ProtectedPassProofFiles,
};
pub use postfix_proof::{NativePostfixProof, NativePostfixProofConfig};
pub use stopped_proof::{NativeCiProofConfig, NativeCiStoppedProof};

#[cfg(test)]
mod tests;
