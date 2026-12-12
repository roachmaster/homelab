//! Runner listener configuration, scoped bearer token loading, and work config loading.

use std::collections::HashMap;

pub(super) fn constant_time_eq(left: &str, right: &str) -> bool {
    let (left, right) = (left.as_bytes(), right.as_bytes());
    if left.len() != right.len() {
        return false;
    }
    let mut difference = 0u8;
    for (a, b) in left.iter().zip(right.iter()) {
        difference |= a ^ b;
    }
    difference == 0
}

/// configured_listener() from runner.py.
pub fn configured_listener(environ: &HashMap<String, String>) -> Result<(u16, bool), String> {
    let raw_port = environ
        .get("FORGE_RUNNER_PORT")
        .cloned()
        .unwrap_or_else(|| "18083".to_string());
    if raw_port.is_empty() || !raw_port.is_ascii() || !raw_port.chars().all(|c| c.is_ascii_digit())
    {
        return Err("Invalid configured runner port".to_string());
    }
    let port: u32 = raw_port
        .parse()
        .map_err(|_| "Invalid configured runner port".to_string())?;
    if !(1..=65535).contains(&port) {
        return Err("Invalid configured runner port".to_string());
    }
    let api_only = environ
        .get("FORGE_RUNNER_API_ONLY")
        .cloned()
        .unwrap_or_else(|| "0".to_string());
    if api_only != "0" && api_only != "1" {
        return Err("Invalid configured API-only mode".to_string());
    }
    Ok((port as u16, api_only == "1"))
}

/// The runner token: CREDENTIALS_DIRECTORY/runner.token,
/// stripped, 32..=128 hex characters.
pub fn load_token(environ: &HashMap<String, String>) -> Result<String, String> {
    let directory = environ
        .get("CREDENTIALS_DIRECTORY")
        .ok_or("CREDENTIALS_DIRECTORY is not set")?;
    let raw = std::fs::read_to_string(format!("{directory}/runner.token"))
        .map_err(|error| format!("Unable to read runner credentials: {error}"))?;
    let token = raw.trim().to_string();
    if token.len() < 32 || token.len() > 128 || !token.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err("Invalid runner credentials".to_string());
    }
    Ok(token)
}

/// Optional independently generated systemd credential for submitting plans only.
pub fn load_task_submit_token(
    env: &HashMap<String, String>,
    runner_token: &str,
) -> Result<Option<String>, String> {
    load_scoped_token(env, "task-submit.token", &[runner_token])
}

/// Keep control credentials independent of the operator and submission-only roles.
pub fn load_task_control_token(
    env: &HashMap<String, String>,
    runner: &str,
    submit: Option<&str>,
) -> Result<Option<String>, String> {
    let mut reserved = vec![runner];
    reserved.extend(submit);
    load_scoped_token(env, "task-control.token", &reserved)
}

/// Independent least-privilege credential scoped exclusively to `POST /forge/v1/dispatch`
/// with `Forge-Destination: drive.packet.notify`.
pub fn load_drive_packet_token(
    env: &HashMap<String, String>,
    runner: &str,
    submit: Option<&str>,
    control: Option<&str>,
) -> Result<Option<String>, String> {
    let mut reserved = vec![runner];
    reserved.extend(submit);
    reserved.extend(control);
    load_scoped_token(env, "drive-packet.token", &reserved)
}

pub(super) fn load_scoped_token(
    env: &HashMap<String, String>,
    file: &str,
    reserved: &[&str],
) -> Result<Option<String>, String> {
    let directory = env
        .get("CREDENTIALS_DIRECTORY")
        .ok_or("CREDENTIALS_DIRECTORY is not set")?;
    let path = std::path::Path::new(directory).join(file);
    let raw = match std::fs::read_to_string(path) {
        Ok(raw) => raw,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err("Unable to read task submission credentials".into()),
    };
    let token = raw.trim();
    if !(32..=128).contains(&token.len())
        || !token.bytes().all(|b| b.is_ascii_hexdigit())
        || reserved.iter().any(|other| constant_time_eq(token, other))
    {
        return Err("Invalid independent task submission credential".into());
    }
    Ok(Some(token.into()))
}

/// Loads and freezes one work config document (the runner's
/// work and usage configs are independent loads of the same
/// shape).
pub fn load_work_config(path: &str) -> Result<forge_work::work_config::WorkApiConfig, String> {
    let raw = std::fs::read(path)
        .map_err(|error| format!("Unable to read work configuration: {error}"))?;
    if raw.len() > forge_work::work_config::MAX_CONFIG_BYTES {
        return Err("Work configuration is too large".to_string());
    }
    let value = forge_ci_common::strict_json::strict_parse(&raw)
        .map_err(|_| "Invalid work configuration".to_string())?;
    forge_work::work_config::parse_work_config(&value)
}
