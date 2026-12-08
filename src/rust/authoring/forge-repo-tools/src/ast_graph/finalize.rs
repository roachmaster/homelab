//! Canonical ordering and reverse edges for the repository dependency graph.
use super::*;

pub(super) fn finalize_graph(
    mut modules: Vec<Value>,
    edges: Vec<Value>,
    complete: bool,
    workspace_root: &str,
    global_files: &BTreeMap<String, String>,
    unsupported_paths: Vec<Value>,
    incomplete_reasons: Vec<String>,
) -> Value {
    let mod_ids: BTreeSet<String> = modules
        .iter()
        .filter_map(|m| m.get("id").and_then(Value::as_str).map(String::from))
        .collect();

    let mut dedup: BTreeMap<(String, String, String, bool, String, String, bool, String), Value> =
        BTreeMap::new();
    for edge in edges {
        let Some(from) = edge.get("from").and_then(Value::as_str) else {
            continue;
        };
        let Some(to) = edge.get("to").and_then(Value::as_str) else {
            continue;
        };
        if from == to || !mod_ids.contains(from) || !mod_ids.contains(to) {
            continue;
        }
        let kind = edge
            .get("kind")
            .and_then(Value::as_str)
            .unwrap_or("normal")
            .to_string();
        let optional = edge
            .get("optional")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let target_cfg = edge.get("target_cfg").cloned().unwrap_or(Value::Null);
        let cfg_key = target_cfg.as_str().unwrap_or("").to_string();
        dedup.insert(
            (
                from.to_string(),
                to.to_string(),
                kind.clone(),
                optional,
                cfg_key,
                edge["features"].to_string(),
                edge["uses_default_features"].as_bool().unwrap_or(true),
                edge["rename"].as_str().unwrap_or("").to_owned(),
            ),
            edge,
        );
    }

    let sorted_edges: Vec<Value> = dedup.into_values().collect();
    let mut deps_map: BTreeMap<String, BTreeMap<String, BTreeSet<String>>> = BTreeMap::new();
    let mut rev_map: BTreeMap<String, BTreeMap<String, BTreeSet<String>>> = BTreeMap::new();
    for mid in &mod_ids {
        deps_map.insert(mid.clone(), BTreeMap::new());
        rev_map.insert(mid.clone(), BTreeMap::new());
    }
    for edge in &sorted_edges {
        let from = edge["from"].as_str().unwrap_or("");
        let to = edge["to"].as_str().unwrap_or("");
        let kind = edge["kind"].as_str().unwrap_or("");
        deps_map
            .entry(from.to_string())
            .or_default()
            .entry(to.to_string())
            .or_default()
            .insert(kind.to_string());
        rev_map
            .entry(to.to_string())
            .or_default()
            .entry(from.to_string())
            .or_default()
            .insert(kind.to_string());
    }

    modules.sort_by(|a, b| {
        a.get("id")
            .and_then(Value::as_str)
            .cmp(&b.get("id").and_then(Value::as_str))
    });
    for m in &mut modules {
        let mid = m["id"].as_str().unwrap_or("").to_string();
        let direct_deps: Vec<Value> = deps_map
            .get(&mid)
            .into_iter()
            .flat_map(|d| d.iter())
            .map(|(dst, kinds)| {
                json!({
                    "id": dst,
                    "edge_kinds": kinds.iter().cloned().collect::<Vec<_>>(),
                })
            })
            .collect();
        let direct_rev: Vec<Value> = rev_map
            .get(&mid)
            .into_iter()
            .flat_map(|d| d.iter())
            .map(|(src, kinds)| {
                json!({
                    "id": src,
                    "edge_kinds": kinds.iter().cloned().collect::<Vec<_>>(),
                })
            })
            .collect();
        if let Some(obj) = m.as_object_mut() {
            obj.insert("direct_dependencies".into(), Value::Array(direct_deps));
            obj.insert("direct_dependents".into(), Value::Array(direct_rev));
        }
    }

    let reasons: Vec<String> = incomplete_reasons
        .into_iter()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let final_complete = complete && unsupported_paths.is_empty() && reasons.is_empty();
    let mut gf_obj = Map::new();
    for (k, v) in global_files {
        gf_obj.insert(k.clone(), Value::String(v.clone()));
    }

    json!({
        "format_version": 1,
        "workspace_root": workspace_root,
        "complete": final_complete,
        "incomplete_reasons": reasons,
        "global_files": Value::Object(gf_obj),
        "unsupported_paths": unsupported_paths,
        "modules": modules,
        "edges": sorted_edges,
    })
}
