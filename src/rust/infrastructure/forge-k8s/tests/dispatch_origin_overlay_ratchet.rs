//! Stage-1 overlay ratchet test for Mission Control dispatch origins.
//!
//! Ensures no Mission Control environment overlay references the removed
//! phantom runner hostname and that every declared dispatch origin uses
//! either a clean `https://` URL or the sanctioned LAN runner endpoint
//! `http://192.168.4.162:18083`.

use serde::Deserialize;
use serde_yaml_ng::Value;
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

const PHANTOM_ORIGIN_HOST: &str = concat!("runner.", "mission-control", ".internal");
const SANCTIONED_LAN_RUNNER_ORIGIN: &str = "http://192.168.4.162:18083";

fn repo_root() -> PathBuf {
    let raw = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../..");
    fs::canonicalize(&raw).expect("canonicalize repo root")
}

fn overlay_files(dir: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    for entry in fs::read_dir(dir)
        .unwrap_or_else(|err| panic!("failed to read overlays at {}: {err}", dir.display()))
    {
        let path = entry.unwrap().path();
        if path.is_dir() {
            files.extend(overlay_files(&path));
        } else if matches!(
            path.extension().and_then(|ext| ext.to_str()),
            Some("yaml" | "yml")
        ) {
            files.push(path);
        }
    }
    files.sort();
    files
}

fn validate_sanctioned_dispatch_origin(value: &str) -> Result<(), String> {
    if value.contains(PHANTOM_ORIGIN_HOST) {
        return Err(format!(
            "references non-existent phantom host `{PHANTOM_ORIGIN_HOST}`: `{value}`"
        ));
    }
    if value == SANCTIONED_LAN_RUNNER_ORIGIN {
        return Ok(());
    }
    if let Some(rest) = value.strip_prefix("https://") {
        if !rest.is_empty()
            && !value.contains('?')
            && !value.contains('#')
            && !value.chars().any(char::is_whitespace)
        {
            return Ok(());
        }
    }
    Err(format!(
        "must be an https:// URL or `{SANCTIONED_LAN_RUNNER_ORIGIN}`, got `{value}`"
    ))
}

fn is_dispatch_origin_key(key: &str) -> bool {
    matches!(
        key,
        "dispatchOrigin" | "dispatch_origin" | "dispatchBaseUrl" | "dispatch_base_url"
    )
}

fn is_dispatch_origin_env(name: &str) -> bool {
    matches!(
        name,
        "FORGE_RELEASE_DISPATCH_ORIGIN"
            | "FORGE_STAGER_DISPATCH_ORIGIN"
            | "FORGE_DISPATCH_BASE_URL"
    )
}

fn collect_dispatch_origins(value: &Value, path: &str, out: &mut Vec<(String, String)>) {
    match value {
        Value::Mapping(map) => {
            if let (Some(Value::String(env_name)), Some(Value::String(env_val))) = (
                map.get(Value::String("name".into())),
                map.get(Value::String("value".into())),
            ) {
                if is_dispatch_origin_env(env_name) {
                    out.push((format!("{path}.{env_name}"), env_val.clone()));
                }
            }
            for (k, v) in map {
                let key_str = k.as_str().unwrap_or("<non-string>");
                let next_path = if path.is_empty() {
                    key_str.to_owned()
                } else {
                    format!("{path}.{key_str}")
                };
                if is_dispatch_origin_key(key_str) {
                    match v {
                        Value::String(s) => out.push((next_path.clone(), s.clone())),
                        other => out.push((next_path.clone(), format!("{other:?}"))),
                    }
                }
                collect_dispatch_origins(v, &next_path, out);
            }
        }
        Value::Sequence(seq) => {
            for (idx, item) in seq.iter().enumerate() {
                collect_dispatch_origins(item, &format!("{path}[{idx}]"), out);
            }
        }
        _ => {}
    }
}

#[test]
fn mission_control_overlays_only_use_sanctioned_dispatch_origins() {
    let env_dir = repo_root().join("src/resources/deploy/k8s/environments/mission-control");
    let files = overlay_files(&env_dir);
    assert!(
        !files.is_empty(),
        "expected mission-control overlay files in {}",
        env_dir.display()
    );

    let mut violations = Vec::new();
    let mut files_with_dispatch_origin = BTreeSet::new();

    for path in &files {
        let rel = path
            .strip_prefix(&env_dir)
            .unwrap_or(path)
            .display()
            .to_string();
        let raw = fs::read_to_string(path)
            .unwrap_or_else(|err| panic!("failed to read {}: {err}", path.display()));
        if raw.contains(PHANTOM_ORIGIN_HOST) {
            violations.push(format!(
                "{rel}: raw overlay text contains `{PHANTOM_ORIGIN_HOST}`"
            ));
        }

        for doc_res in serde_yaml_ng::Deserializer::from_str(&raw) {
            let doc = Value::deserialize(doc_res)
                .unwrap_or_else(|err| panic!("failed to parse YAML {rel}: {err}"));
            let mut origins = Vec::new();
            collect_dispatch_origins(&doc, "", &mut origins);
            for (field_path, origin) in origins {
                if field_path.ends_with("dispatchOrigin") {
                    files_with_dispatch_origin.insert(rel.clone());
                }
                if let Err(reason) = validate_sanctioned_dispatch_origin(&origin) {
                    violations.push(format!("{rel} ({field_path}): {reason}"));
                }
            }
        }
    }

    assert!(
        violations.is_empty(),
        "unsanctioned dispatch origin(s) in mission-control overlays:\n  - {}",
        violations.join("\n  - ")
    );
    for required_file in [
        "forge-branch-guardian.yaml",
        "forge-event-relay.yaml",
        "forge-github-observer.yaml",
    ] {
        assert!(
            files_with_dispatch_origin.contains(required_file),
            "expected ratchet to inspect dispatchOrigin in {required_file}"
        );
    }
}

#[test]
fn ratchet_rejects_phantom_and_unsanctioned_http_origins() {
    assert!(validate_sanctioned_dispatch_origin("http://192.168.4.162:18083").is_ok());
    assert!(validate_sanctioned_dispatch_origin("https://runner.example").is_ok());
    assert!(validate_sanctioned_dispatch_origin("https://runner.example:8443").is_ok());

    let phantom_https = format!("https://{PHANTOM_ORIGIN_HOST}");
    let phantom_http = format!("http://{PHANTOM_ORIGIN_HOST}");
    for invalid in [
        phantom_https.as_str(),
        phantom_http.as_str(),
        "http://127.0.0.1:18083",
        "http://insecure.example",
        "http://192.168.4.162:18083/",
        "ftp://192.168.4.162:18083",
        "https://",
        "https://runner.example?foo=bar",
        "https://runner.example#frag",
        "",
    ] {
        assert!(
            validate_sanctioned_dispatch_origin(invalid).is_err(),
            "expected `{invalid}` to be rejected"
        );
    }
}
