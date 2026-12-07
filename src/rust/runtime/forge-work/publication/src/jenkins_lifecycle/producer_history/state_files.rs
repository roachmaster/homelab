use std::io::{Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use forge_ci_common::events::validate_build_url;
use serde_json::Value;

use super::contracts::{HISTORY_FILE, LIFECYCLE_ORDER};

// -- small state-file helpers -------------------------------------------------

/// Read a small JSON object file from the worker's own state
/// directory, with the symlink/size guards of _read_json_file.
pub(in crate::publication::jenkins_lifecycle) fn read_json_file(
    path: &Path,
) -> Option<serde_json::Map<String, Value>> {
    if std::fs::symlink_metadata(path)
        .map(|meta| meta.file_type().is_symlink())
        .unwrap_or(false)
    {
        return None;
    }
    let mut file = std::fs::File::open(path).ok()?;
    let mut raw = Vec::new();
    Read::take(&mut file, 1024 * 1024 + 1)
        .read_to_end(&mut raw)
        .ok()?;
    if raw.len() > 1024 * 1024 {
        return None;
    }
    let value: Value = serde_json::from_slice(&raw).ok()?;
    value.as_object().cloned()
}

pub(in crate::publication::jenkins_lifecycle) fn read_history(
    directory: &Path,
) -> Vec<serde_json::Map<String, Value>> {
    let path = directory.join(HISTORY_FILE);
    let mut records = Vec::new();
    if std::fs::symlink_metadata(&path)
        .map(|meta| meta.file_type().is_symlink())
        .unwrap_or(false)
    {
        return records;
    }
    let Ok(raw) = std::fs::read(&path) else {
        return records;
    };
    if raw.len() > 1024 * 1024 {
        return Vec::new();
    }
    for line in raw.split(|byte| *byte == b'\n') {
        if line.iter().all(|byte| byte.is_ascii_whitespace()) {
            continue;
        }
        let Ok(record) = serde_json::from_slice::<Value>(line) else {
            continue;
        };
        if let Some(object) = record.as_object() {
            if object
                .get("state")
                .and_then(Value::as_str)
                .is_some_and(|state| LIFECYCLE_ORDER.contains(&state))
            {
                records.push(object.clone());
            }
        }
    }
    records
}

pub(super) fn append_history(directory: &Path, record: &serde_json::Map<String, Value>) {
    let path = directory.join(HISTORY_FILE);
    let line = format!("{}\n", Value::Object(record.clone()));
    let mut options = std::fs::OpenOptions::new();
    options
        .write(true)
        .create(true)
        .append(true)
        .custom_flags(crate::publication::durable_files::O_NOFOLLOW)
        .mode(0o600);
    if let Ok(mut file) = options.open(path) {
        let _ = file.write_all(line.as_bytes());
        let _ = file.sync_all();
    }
}

/// Return the endpoint (origin) from the Rust CLI's Jenkins config
/// file; credentials in the same file are never parsed or retained.
pub(super) fn read_jenkins_cli_endpoint(config_path: &Path) -> Option<String> {
    if std::fs::symlink_metadata(config_path)
        .map(|meta| meta.file_type().is_symlink())
        .unwrap_or(false)
    {
        return None;
    }
    let raw = std::fs::read(config_path).ok()?;
    if raw.len() > 64 * 1024 {
        return None;
    }
    let value: Value = serde_json::from_slice(&raw).ok()?;
    value.get("endpoint")?.as_str().map(str::to_string)
}

/// Jenkins build URL for a job: <origin>/job/<segments>/<number>/,
/// or None when the result does not validate against the origin.
pub(super) fn build_url_for(origin: &str, job_name: &str, build_number: &Value) -> Option<String> {
    let url = format!(
        "{}/job/{}/{}/",
        origin,
        job_name.replace('/', "/job/"),
        display_value(build_number)
    );
    validate_build_url(&url, Some(origin)).ok()
}

/// Python f-string rendering of a JSON scalar for summaries and URLs.
pub(in crate::publication::jenkins_lifecycle) fn display_value(value: &Value) -> String {
    match value {
        Value::Null => "None".to_string(),
        Value::Bool(flag) => if *flag { "True" } else { "False" }.to_string(),
        Value::Number(number) => number.to_string(),
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}
