use super::schema::validate_graph_schema;
use crate::error::RepoToolError;
use crate::ports::{RepoProcRequest, RepoProcResponse};
use forge_core::io_client::IoClient;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

fn decode_utf8(raw: &[u8], label: &str) -> Result<String, RepoToolError> {
    std::str::from_utf8(raw)
        .map(String::from)
        .map_err(|_| RepoToolError::Config(format!("{label} returned non-UTF-8 path: {raw:?}")))
}

/// Detect NUL-safe `(changed_files, deleted_files)` relative to `repo_root`.
pub fn detect_git_changes<P>(
    proc: &P,
    repo_root: &Path,
    base_ref: &str,
) -> Result<(Vec<String>, Vec<String>), RepoToolError>
where
    P: IoClient<Request = RepoProcRequest, Response = RepoProcResponse, Error = RepoToolError>,
{
    let mut changed = BTreeSet::new();
    let mut deleted = BTreeSet::new();
    let is_range = base_ref.contains("..");

    let mut diff_req = RepoProcRequest::captured(
        "git",
        vec![
            "diff".into(),
            "--name-status".into(),
            "--no-renames".into(),
            "-z".into(),
            base_ref.to_string(),
        ],
    );
    diff_req.cwd = Some(repo_root.to_path_buf());
    let resp = proc.execute(diff_req)?;
    if resp.exit_code != 0 {
        return Err(RepoToolError::Process(format!(
            "git diff failed (exit {}): {}",
            resp.exit_code,
            resp.stderr_str().trim()
        )));
    }

    let tokens: Vec<&[u8]> = resp.stdout.split(|&b| b == 0).collect();
    let mut i = 0usize;
    while i < tokens.len() {
        let status_raw = tokens[i];
        if status_raw.is_empty() {
            i += 1;
            continue;
        }
        let status = decode_utf8(status_raw, "git diff status")?;
        if status.starts_with('R') || status.starts_with('C') {
            if i + 2 >= tokens.len() {
                return Err(RepoToolError::Parse(
                    "malformed git diff -z rename/copy record".into(),
                ));
            }
            let old_p = decode_utf8(tokens[i + 1], "git diff old path")?;
            let new_p = decode_utf8(tokens[i + 2], "git diff new path")?;
            if !old_p.is_empty() {
                changed.insert(old_p.clone());
                deleted.insert(old_p);
            }
            if !new_p.is_empty() {
                changed.insert(new_p);
            }
            i += 3;
            continue;
        }
        if i + 1 >= tokens.len() {
            return Err(RepoToolError::Parse("malformed git diff -z record".into()));
        }
        let path = decode_utf8(tokens[i + 1], "git diff path")?;
        if !path.is_empty() {
            changed.insert(path.clone());
            if status.starts_with('D') {
                deleted.insert(path);
            }
        }
        i += 2;
    }

    if !is_range {
        let mut untracked_req = RepoProcRequest::captured(
            "git",
            vec![
                "ls-files".into(),
                "--others".into(),
                "--exclude-standard".into(),
                "-z".into(),
            ],
        );
        untracked_req.cwd = Some(repo_root.to_path_buf());
        let uresp = proc.execute(untracked_req)?;
        if uresp.exit_code != 0 {
            return Err(RepoToolError::Process(format!(
                "git ls-files failed (exit {}): {}",
                uresp.exit_code,
                uresp.stderr_str().trim()
            )));
        }
        for entry in uresp.stdout.split(|&b| b == 0) {
            if entry.is_empty() {
                continue;
            }
            let path = decode_utf8(entry, "git ls-files")?;
            if !path.is_empty() {
                changed.insert(path);
            }
        }
    }

    Ok((changed.into_iter().collect(), deleted.into_iter().collect()))
}

fn file_hashes_from_graph(graph: &Value) -> BTreeMap<String, String> {
    let mut hashes = BTreeMap::new();
    for (path, digest) in graph["embedded_input_digests"]
        .as_object()
        .into_iter()
        .flatten()
    {
        if let Some(sha) = digest.as_str() {
            hashes.insert(path.clone(), sha.to_owned());
        }
    }
    for m in graph
        .get("modules")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        for f in m
            .get("files")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            if let Some(p) = f.get("path").and_then(Value::as_str) {
                let sha = f.get("sha256").and_then(Value::as_str).unwrap_or("");
                hashes.insert(p.to_string(), sha.to_string());
            }
        }
    }
    hashes
}

/// Compare two `ast-graph.yaml` snapshots by file SHA-256, `global_files`, and crate `content_sha256`.
pub fn detect_ast_baseline_changed_files(
    baseline_graph: &Value,
    current_graph: &Value,
) -> Result<Vec<String>, RepoToolError> {
    validate_graph_schema(baseline_graph, "AST_BASELINE")?;
    validate_graph_schema(current_graph, "AST graph")?;

    let prev = file_hashes_from_graph(baseline_graph);
    let now = file_hashes_from_graph(current_graph);
    let mut changed = BTreeSet::new();
    for p in prev.keys().chain(now.keys()) {
        if prev.get(p) != now.get(p) {
            changed.insert(p.clone());
        }
    }

    let prev_g = baseline_graph
        .get("global_files")
        .and_then(Value::as_object);
    let now_g = current_graph.get("global_files").and_then(Value::as_object);
    let mut all_g: BTreeSet<&str> = BTreeSet::new();
    if let Some(m) = prev_g {
        all_g.extend(m.keys().map(String::as_str));
    }
    if let Some(m) = now_g {
        all_g.extend(m.keys().map(String::as_str));
    }
    for gp in all_g {
        if prev_g.and_then(|m| m.get(gp)) != now_g.and_then(|m| m.get(gp)) {
            changed.insert(gp.to_string());
        }
    }

    let prev_mods: BTreeMap<&str, &Value> = baseline_graph
        .get("modules")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|m| m.get("id").and_then(Value::as_str).map(|id| (id, m)))
        .collect();
    let now_mods: BTreeMap<&str, &Value> = current_graph
        .get("modules")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|m| m.get("id").and_then(Value::as_str).map(|id| (id, m)))
        .collect();
    let all_mids: BTreeSet<&str> = prev_mods.keys().chain(now_mods.keys()).copied().collect();
    for mid in all_mids {
        let pm = prev_mods.get(mid).copied();
        let nm = now_mods.get(mid).copied();
        if pm.and_then(|m| m.get("content_sha256")) != nm.and_then(|m| m.get("content_sha256")) {
            if let Some(m) = nm.or(pm) {
                if m.get("kind").and_then(Value::as_str) == Some("rust_crate") {
                    if let Some(mp) = m
                        .get("path")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                    {
                        let prefix = format!("{mp}/");
                        if !changed.iter().any(|c| c.starts_with(&prefix)) {
                            changed.insert(format!("{mp}/Cargo.toml"));
                        }
                    }
                }
            }
        }
    }

    Ok(changed.into_iter().collect())
}
