use crate::error::RepoToolError;
use serde_json::Value;
use std::collections::BTreeSet;

const VALID_MODULE_KINDS: &[&str] = &[
    "rust_crate",
    "rust_module",
    "python_module",
    "ui_asset_group",
];

const VALID_EDGE_KINDS: &[&str] = &["normal", "dev", "build", "mod", "import", "asset"];

/// Strictly validate canonical `ast-graph.yaml` (`format_version: 1`) schema.
pub fn validate_graph_schema(graph: &Value, label: &str) -> Result<(), RepoToolError> {
    let obj = graph
        .as_object()
        .ok_or_else(|| RepoToolError::Config(format!("{label}: expected a YAML mapping")))?;
    let fmt_ver = obj.get("format_version");
    if fmt_ver.and_then(Value::as_i64) != Some(1) {
        return Err(RepoToolError::Config(format!(
            "{label}: unsupported or missing format_version {fmt_ver:?} (expected 1)"
        )));
    }
    if !obj.get("complete").is_some_and(Value::is_boolean) {
        return Err(RepoToolError::Config(format!(
            "{label}: 'complete' must be a boolean"
        )));
    }
    let modules = obj
        .get("modules")
        .and_then(Value::as_array)
        .ok_or_else(|| RepoToolError::Config(format!("{label}: 'modules' must be a list")))?;

    let mut seen_ids = BTreeSet::new();
    for (idx, m) in modules.iter().enumerate() {
        let mobj = m.as_object().ok_or_else(|| {
            RepoToolError::Config(format!("{label}: modules[{idx}] must be a mapping"))
        })?;
        let mid = mobj
            .get("id")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| {
                RepoToolError::Config(format!(
                    "{label}: modules[{idx}].id must be a non-empty string"
                ))
            })?;
        if !seen_ids.insert(mid.to_string()) {
            return Err(RepoToolError::Config(format!(
                "{label}: duplicate module id {mid:?}"
            )));
        }
        let kind = mobj.get("kind").and_then(Value::as_str).unwrap_or("");
        if !VALID_MODULE_KINDS.contains(&kind) {
            return Err(RepoToolError::Config(format!(
                "{label}: modules[{idx}] ({mid}) has invalid kind {kind:?}"
            )));
        }
        if !mobj.get("path").is_some_and(Value::is_string) {
            return Err(RepoToolError::Config(format!(
                "{label}: modules[{idx}] ({mid}).path must be a string"
            )));
        }
        if let Some(pm) = mobj.get("portal_member") {
            if !pm.is_boolean() {
                return Err(RepoToolError::Config(format!(
                    "{label}: modules[{idx}] ({mid}).portal_member must be a boolean"
                )));
            }
        }
        let files = mobj.get("files").and_then(Value::as_array).ok_or_else(|| {
            RepoToolError::Config(format!(
                "{label}: modules[{idx}] ({mid}).files must be a list"
            ))
        })?;
        for (fidx, fentry) in files.iter().enumerate() {
            let fobj = fentry.as_object().ok_or_else(|| {
                RepoToolError::Config(format!(
                    "{label}: modules[{idx}].files[{fidx}] must be a mapping"
                ))
            })?;
            let ok = fobj
                .get("path")
                .and_then(Value::as_str)
                .is_some_and(|s| !s.trim().is_empty());
            if !ok {
                return Err(RepoToolError::Config(format!(
                    "{label}: modules[{idx}].files[{fidx}].path must be a non-empty string"
                )));
            }
        }
    }

    let edges = obj
        .get("edges")
        .and_then(Value::as_array)
        .ok_or_else(|| RepoToolError::Config(format!("{label}: 'edges' must be a list")))?;
    for (idx, edge) in edges.iter().enumerate() {
        let eobj = edge.as_object().ok_or_else(|| {
            RepoToolError::Config(format!("{label}: edges[{idx}] must be a mapping"))
        })?;
        for endpoint in ["from", "to"] {
            let val = eobj
                .get(endpoint)
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    RepoToolError::Config(format!(
                        "{label}: edges[{idx}].{endpoint} must be a non-empty string"
                    ))
                })?;
            if !seen_ids.contains(val) {
                return Err(RepoToolError::Config(format!(
                    "{label}: edges[{idx}].{endpoint} references unknown module {val:?}"
                )));
            }
        }
        let kind = eobj.get("kind").and_then(Value::as_str).unwrap_or("");
        if !VALID_EDGE_KINDS.contains(&kind) {
            return Err(RepoToolError::Config(format!(
                "{label}: edges[{idx}].kind invalid: {kind:?}"
            )));
        }
    }

    if let Some(gf) = obj.get("global_files") {
        let gf_obj = gf.as_object().ok_or_else(|| {
            RepoToolError::Config(format!(
                "{label}: 'global_files' must be a string->string mapping"
            ))
        })?;
        if !gf_obj.values().all(Value::is_string) {
            return Err(RepoToolError::Config(format!(
                "{label}: 'global_files' must be a string->string mapping"
            )));
        }
    }
    Ok(())
}
