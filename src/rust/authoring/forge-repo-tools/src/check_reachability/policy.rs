//! Contract, chart, and `boot-check.yaml` reachability policy loaders.

use crate::error::RepoToolError;
use crate::ports::{RepoFsRequest, RepoFsResponse};
use crate::yaml_io::load_yaml_strict;
use forge_core::io_client::IoClient;
use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// One dispatch destination discovered in contracts or Helm charts.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct DeclaredDestination {
    pub destination: String,
    pub source: String,
    /// Optional `contracts/<file>.yaml` template source if declared in a contract YAML.
    pub contract_rel: Option<String>,
}

/// One JetStream durable consumer discovered in charts or stream manifests.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct DeclaredConsumer {
    pub stream: String,
    pub consumer: String,
    pub source: String,
}

impl DeclaredConsumer {
    pub fn key(&self) -> String {
        format!("{}/{}", self.stream, self.consumer)
    }
}

/// Explicitly tracked deferred consumer in `boot-check.yaml` (e.g. out-of-fence pending slice).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DeferredConsumerPolicy {
    pub stream: String,
    pub consumer: String,
    pub owner_slice: String,
    pub reason: String,
}

/// Explicitly tracked deferred or conformance-only registrar in `boot-check.yaml`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DeferredRegistrarPolicy {
    pub registrar: String,
    pub owner_slice: String,
    pub reason: String,
}

/// Positive production entrypoint ratchet declared in `boot-check.yaml`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RequiredEntrypointPolicy {
    pub kind: String,
    pub name: String,
    pub caller_hint: String,
}

/// Reachability policy section parsed from `boot-check.yaml`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ReachabilityPolicy {
    pub deferred_consumers: Vec<DeferredConsumerPolicy>,
    pub deferred_registrars: Vec<DeferredRegistrarPolicy>,
    pub required_production_entrypoints: Vec<RequiredEntrypointPolicy>,
}

fn is_file<F>(fs: &F, path: &Path) -> Result<bool, RepoToolError>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
{
    match fs.execute(RepoFsRequest::IsFile(path.to_path_buf()))? {
        RepoFsResponse::Bool(b) => Ok(b),
        _ => Err(RepoToolError::Io("unexpected IsFile response".into())),
    }
}

fn is_dir<F>(fs: &F, path: &Path) -> Result<bool, RepoToolError>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
{
    match fs.execute(RepoFsRequest::IsDir(path.to_path_buf()))? {
        RepoFsResponse::Bool(b) => Ok(b),
        _ => Err(RepoToolError::Io("unexpected IsDir response".into())),
    }
}

fn read_utf8<F>(fs: &F, path: &Path) -> Result<String, RepoToolError>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
{
    match fs.execute(RepoFsRequest::ReadBytes(path.to_path_buf()))? {
        RepoFsResponse::Bytes(bytes) => String::from_utf8(bytes)
            .map_err(|e| RepoToolError::Parse(format!("UTF-8 error in {}: {e}", path.display()))),
        _ => Err(RepoToolError::Io("unexpected ReadBytes response".into())),
    }
}

fn walk_files<F>(fs: &F, root: &Path) -> Result<Vec<PathBuf>, RepoToolError>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
{
    match fs.execute(RepoFsRequest::WalkFiles {
        root: root.to_path_buf(),
        skip_dirs: vec!["target".into(), ".git".into(), "node_modules".into()],
    })? {
        RepoFsResponse::Paths(paths) => Ok(paths),
        _ => Err(RepoToolError::Io("unexpected WalkFiles response".into())),
    }
}

/// Load optional `reachability:` policy section from `boot-check.yaml`.
pub fn load_reachability_policy<F>(
    fs: &F,
    rust_root: &Path,
) -> Result<ReachabilityPolicy, RepoToolError>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
{
    let candidates = [
        rust_root.join("authoring/forge-repo-tools/resources/boot-check.yaml"),
        rust_root.join("forge-repo-tools/resources/boot-check.yaml"),
        rust_root.join("boot-check.yaml"),
    ];
    let Some(path) = candidates
        .iter()
        .find(|p| is_file(fs, p).unwrap_or(false))
        .cloned()
    else {
        return Ok(ReachabilityPolicy::default());
    };
    let raw = read_utf8(fs, &path)?;
    let doc = load_yaml_strict(&raw)?;
    let Some(reach) = doc.get("reachability") else {
        return Ok(ReachabilityPolicy::default());
    };
    let obj = reach.as_object().ok_or_else(|| {
        RepoToolError::Parse(format!(
            "{}: `reachability` must be a mapping",
            path.display()
        ))
    })?;

    let mut policy = ReachabilityPolicy::default();
    if let Some(items) = obj.get("deferred_consumers") {
        let arr = items.as_array().ok_or_else(|| {
            RepoToolError::Parse("reachability.deferred_consumers must be a list".into())
        })?;
        for item in arr {
            policy.deferred_consumers.push(DeferredConsumerPolicy {
                stream: req_str(item, "stream", "deferred_consumers")?,
                consumer: req_str(item, "consumer", "deferred_consumers")?,
                owner_slice: req_str(item, "owner_slice", "deferred_consumers")?,
                reason: req_str(item, "reason", "deferred_consumers")?,
            });
        }
    }
    if let Some(items) = obj.get("deferred_registrars") {
        let arr = items.as_array().ok_or_else(|| {
            RepoToolError::Parse("reachability.deferred_registrars must be a list".into())
        })?;
        for item in arr {
            policy.deferred_registrars.push(DeferredRegistrarPolicy {
                registrar: req_str(item, "registrar", "deferred_registrars")?,
                owner_slice: req_str(item, "owner_slice", "deferred_registrars")?,
                reason: req_str(item, "reason", "deferred_registrars")?,
            });
        }
    }
    if let Some(items) = obj.get("required_production_entrypoints") {
        let arr = items.as_array().ok_or_else(|| {
            RepoToolError::Parse(
                "reachability.required_production_entrypoints must be a list".into(),
            )
        })?;
        for item in arr {
            policy
                .required_production_entrypoints
                .push(RequiredEntrypointPolicy {
                    kind: req_str(item, "kind", "required_production_entrypoints")?,
                    name: req_str(item, "name", "required_production_entrypoints")?,
                    caller_hint: req_str(item, "caller_hint", "required_production_entrypoints")?,
                });
        }
    }

    Ok(policy)
}

fn req_str(item: &Value, field: &str, section: &str) -> Result<String, RepoToolError> {
    let val = item
        .get(field)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            RepoToolError::Parse(format!(
                "reachability.{section} entry missing non-empty string field `{field}`"
            ))
        })?;
    Ok(val.to_string())
}

/// Discover all dispatch destinations declared in `src/rust/contracts/*.yaml` and Helm charts.
pub fn discover_declared_destinations<F>(
    fs: &F,
    repo_root: &Path,
    rust_root: &Path,
) -> Result<Vec<DeclaredDestination>, RepoToolError>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
{
    let mut out = BTreeMap::<String, DeclaredDestination>::new();

    // 1. Contract YAMLs under `src/rust/contracts/`.
    let contracts_dir = rust_root.join("contracts");
    if is_dir(fs, &contracts_dir)? {
        for path in walk_files(fs, &contracts_dir)? {
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if !name.ends_with(".yaml") || name.ends_with(".schema.yaml") {
                continue;
            }
            let raw = read_utf8(fs, &path)?;
            let doc = load_yaml_strict(&raw)?;
            let rel_source = format!("src/rust/contracts/{name}");
            let contract_rel = format!("contracts/{name}");

            if let Some(dests) = doc.get("destinations").and_then(Value::as_array) {
                for item in dests {
                    if let Some(wire) = item
                        .get("wire")
                        .or_else(|| item.get("destination"))
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        out.entry(wire.to_string())
                            .or_insert_with(|| DeclaredDestination {
                                destination: wire.to_string(),
                                source: rel_source.clone(),
                                contract_rel: Some(contract_rel.clone()),
                            });
                    }
                }
            }
            if let Some(routes) = doc.get("routes").and_then(Value::as_array) {
                for item in routes {
                    if let Some(dest) = item
                        .get("destination")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        out.entry(dest.to_string())
                            .or_insert_with(|| DeclaredDestination {
                                destination: dest.to_string(),
                                source: rel_source.clone(),
                                contract_rel: Some(contract_rel.clone()),
                            });
                    }
                }
            }
        }
    }

    // 2. Helm charts under `src/resources/deploy/k8s/charts/` declaring `Forge-Destination: ...`.
    let charts_dir = repo_root.join("src/resources/deploy/k8s/charts");
    if is_dir(fs, &charts_dir)? {
        for path in walk_files(fs, &charts_dir)? {
            let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
            if !matches!(ext, "yaml" | "yml" | "tpl" | "json") {
                continue;
            }
            let raw = read_utf8(fs, &path)?;
            let rel = path
                .strip_prefix(repo_root)
                .map(|p| p.to_string_lossy().replace('\\', "/"))
                .unwrap_or_else(|_| path.display().to_string());
            for dest in extract_forge_destination_headers(&raw) {
                out.entry(dest.clone())
                    .or_insert_with(|| DeclaredDestination {
                        destination: dest,
                        source: rel.clone(),
                        contract_rel: None,
                    });
            }
        }
    }

    Ok(out.into_values().collect())
}

fn extract_forge_destination_headers(text: &str) -> Vec<String> {
    let mut found = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('#') {
            continue;
        }
        if let Some(idx) = trimmed.find("Forge-Destination:") {
            let after = &trimmed[idx + "Forge-Destination:".len()..];
            let candidate = after
                .trim()
                .trim_matches(|c: char| matches!(c, '"' | '\'' | ',' | ']' | '}' | '\\'));
            if is_valid_destination_token(candidate) {
                found.push(candidate.to_string());
            }
        }
    }
    found
}

fn is_valid_destination_token(s: &str) -> bool {
    !s.is_empty()
        && !s.contains("{{")
        && !s.contains('$')
        && s.contains('.')
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
}

/// Discover all JetStream durable consumers declared in stream manifests and NATS config.
pub fn discover_declared_consumers<F>(
    fs: &F,
    repo_root: &Path,
) -> Result<Vec<DeclaredConsumer>, RepoToolError>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
{
    let mut out = BTreeMap::<(String, String), DeclaredConsumer>::new();

    // 1. `src/resources/deploy/k8s/environments/mission-control/forge-jetstream-streams.yaml`.
    let streams_rel =
        "src/resources/deploy/k8s/environments/mission-control/forge-jetstream-streams.yaml";
    let streams_path = repo_root.join(streams_rel);
    if is_file(fs, &streams_path)? {
        let raw = read_utf8(fs, &streams_path)?;
        let doc = load_yaml_strict(&raw)?;

        for pool in string_list(&doc, "task_pools") {
            insert_consumer(&mut out, "FORGE_TASKS", &pool, streams_rel);
        }
        for role in string_list(&doc, "release_consumers") {
            insert_consumer(&mut out, "FORGE_RELEASES", &role, streams_rel);
        }
        let ws = string_list(&doc, "workspace_consumers");
        for agent in &ws {
            insert_consumer(&mut out, "FORGE_WORKSPACES", agent, streams_rel);
            insert_consumer(
                &mut out,
                "FORGE_WORKSPACES",
                &format!("pvc-ready-{agent}"),
                streams_rel,
            );
        }
        if doc
            .get("guardian_streams")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            for tier in ["main", "rc", "release"] {
                insert_consumer(&mut out, "FORGE_GUARDIANS", tier, streams_rel);
            }
            if !ws.is_empty() {
                insert_consumer(&mut out, "FORGE_GUARDIANS", "main-pr-ready", streams_rel);
            }
        }
        // Optional explicit `consumers:` list for generic fixtures/streams (`{ stream, consumer }`).
        if let Some(extra) = doc.get("consumers").and_then(Value::as_array) {
            for item in extra {
                if let (Some(stream), Some(consumer)) = (
                    item.get("stream").and_then(Value::as_str),
                    item.get("consumer").and_then(Value::as_str),
                ) {
                    insert_consumer(&mut out, stream.trim(), consumer.trim(), streams_rel);
                }
            }
        }
    }

    // 2. `src/resources/deploy/k8s/charts/forge-jetstream/files/nats-server.conf`
    //    explicit `$JS.API.CONSUMER.MSG.NEXT.<STREAM>.<CONSUMER>` grants.
    let nats_rel = "src/resources/deploy/k8s/charts/forge-jetstream/files/nats-server.conf";
    let nats_path = repo_root.join(nats_rel);
    if is_file(fs, &nats_path)? {
        let raw = read_utf8(fs, &nats_path)?;
        for (stream, consumer) in extract_nats_conf_consumers(&raw) {
            insert_consumer(&mut out, &stream, &consumer, nats_rel);
        }
    }

    Ok(out.into_values().collect())
}

fn insert_consumer(
    out: &mut BTreeMap<(String, String), DeclaredConsumer>,
    stream: &str,
    consumer: &str,
    source: &str,
) {
    if stream.is_empty() || consumer.is_empty() {
        return;
    }
    out.entry((stream.to_string(), consumer.to_string()))
        .or_insert_with(|| DeclaredConsumer {
            stream: stream.to_string(),
            consumer: consumer.to_string(),
            source: source.to_string(),
        });
}

fn string_list(doc: &Value, key: &str) -> Vec<String> {
    doc.get(key)
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

fn extract_nats_conf_consumers(raw: &str) -> BTreeSet<(String, String)> {
    const PREFIX: &str = "$JS.API.CONSUMER.MSG.NEXT.";
    let mut found = BTreeSet::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('#') {
            continue;
        }
        let mut cursor = trimmed;
        while let Some(idx) = cursor.find(PREFIX) {
            let after = &cursor[idx + PREFIX.len()..];
            let token: String = after
                .chars()
                .take_while(|c| {
                    c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '>' | '*')
                })
                .collect();
            if let Some((stream, consumer)) = token.split_once('.') {
                if !stream.is_empty()
                    && !consumer.is_empty()
                    && consumer != ">"
                    && consumer != "*"
                    && !consumer.contains('.')
                {
                    found.insert((stream.to_string(), consumer.to_string()));
                }
            }
            cursor = after;
        }
    }
    found
}
