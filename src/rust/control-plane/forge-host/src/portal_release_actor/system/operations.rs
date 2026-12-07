//! System port operations: systemctl, release authorization, git main,
//! the entry bridge, and candidate unit lifecycle.

use std::path::Path;

use serde_json::{json, Map, Value};

use super::{strings, SystemPort};
use crate::portal_release_actor::config::{decode, ActorConfig, ENTRY_SOCKET, ENTRY_UNIT, UNIT};

pub(super) fn port_show(port: &dyn SystemPort, key: &str) -> Result<String, String> {
    let raw = port.call(
        &strings(&["/usr/bin/systemctl", "show", UNIT, "-p", key, "--value"]),
        30.0,
        None,
    )?;
    Ok(String::from_utf8_lossy(&raw).trim().to_string())
}

pub(super) fn port_authorize(
    port: &dyn SystemPort,
    job: &Value,
    authority: &Value,
    start: bool,
    plan_sha256: Option<&str>,
) -> Result<bool, String> {
    let release_id = job
        .get("release_id")
        .and_then(Value::as_str)
        .ok_or("Invalid release UUID")?;
    let token = authority
        .get("lease_token")
        .and_then(Value::as_str)
        .ok_or("Invalid release UUID")?;
    let generation = authority
        .get("generation")
        .and_then(Value::as_i64)
        .ok_or("Invalid release generation")?;
    let query = format!(
        "SELECT forge_agent.delivery_actor_authorize('{release_id}'::uuid,{generation},'{token}'::uuid,{});",
        if start { "true" } else { "false" }
    );
    let raw = port.call(
        &strings(&[
            "/usr/sbin/runuser",
            "-u",
            "postgres",
            "--",
            "/usr/bin/psql",
            "-X",
            "-A",
            "-t",
            "-v",
            "ON_ERROR_STOP=1",
            "-d",
            "forge_agent",
            "-f",
            "-",
        ]),
        30.0,
        Some(query.as_bytes()),
    )?;
    if raw.len() > 16384 {
        return Err("Oversized release authority response".to_string());
    }
    let result = decode(&raw)?;
    Ok(result.get("allowed") == Some(&Value::Bool(true))
        && result.get("job") == Some(job)
        && (plan_sha256.is_none()
            || (result.get("checkpointed") == Some(&Value::Bool(true))
                && result.get("plan_sha256").and_then(Value::as_str) == plan_sha256)))
}

pub(super) fn port_current(port: &dyn SystemPort) -> Result<Map<String, Value>, String> {
    let value = port.show("ExecStart")?;
    // { path=<path> ; argv[]=<argv> ; ignore_errors=...
    let inner = value
        .strip_prefix("{ path=")
        .ok_or("Unknown service command schema")?;
    let (path, rest) = inner
        .split_once(" ; argv[]=")
        .ok_or("Unknown service command schema")?;
    let (argv_text, _) = rest
        .split_once(" ; ignore_errors=")
        .ok_or("Unknown service command schema")?;
    let argv = shell_split(argv_text)?;
    if argv.len() != 4 || argv[1] != "serve" || argv[2] != "--config" || path != argv[0] {
        return Err("Unexpected portal service command".to_string());
    }
    let pid: i64 = port
        .show("MainPID")?
        .parse()
        .map_err(|_| "Unknown portal service command".to_string())?;
    let process_binary = if pid != 0 {
        std::fs::read_link(format!("/proc/{pid}/exe"))
            .ok()
            .map(|path| Value::String(path.to_string_lossy().into_owned()))
            .unwrap_or(Value::Null)
    } else {
        Value::Null
    };
    let mut current = Map::new();
    current.insert("binary".to_string(), Value::String(argv[0].clone()));
    current.insert("config".to_string(), Value::String(argv[3].clone()));
    current.insert("pid".to_string(), json!(pid));
    current.insert("process_binary".to_string(), process_binary);
    current.insert(
        "service_type".to_string(),
        Value::String(port.show("Type")?),
    );
    current.insert(
        "active_state".to_string(),
        Value::String(port.show("ActiveState")?),
    );
    current.insert(
        "sub_state".to_string(),
        Value::String(port.show("SubState")?),
    );
    current.insert("startup_job".to_string(), json!(port.restart_pending()?));
    Ok(current)
}

pub(super) fn port_main_head(
    port: &dyn SystemPort,
    config: &ActorConfig,
) -> Result<String, String> {
    let result = port.call(
        &strings(&[
            "/usr/sbin/runuser",
            "-u",
            &config.source_account,
            "--",
            "/usr/bin/env",
            "-i",
            "HOME=/home/lrocha",
            "PATH=/usr/bin:/bin",
        ])
        .into_iter()
        .chain([
            format!(
                "GH_CONFIG_DIR={}",
                config.source_github_config_dir.display()
            ),
            "GIT_CONFIG_NOSYSTEM=1".to_string(),
            "GIT_CONFIG_GLOBAL=/dev/null".to_string(),
            "/usr/bin/git".to_string(),
            "-c".to_string(),
            "credential.helper=!/usr/bin/gh auth git-credential".to_string(),
            "ls-remote".to_string(),
            "--exit-code".to_string(),
            format!("https://github.com/{}.git", config.repository),
            "refs/heads/main".to_string(),
        ])
        .collect::<Vec<_>>(),
        45.0,
        None,
    )?;
    let text = String::from_utf8_lossy(&result).into_owned();
    let rows: Vec<&str> = text.lines().collect();
    if rows.len() != 1 {
        return Err("Unconfirmed current main".to_string());
    }
    let parts: Vec<&str> = rows[0].split_whitespace().collect();
    if parts.len() < 2
        || parts[1..] != ["refs/heads/main"]
        || parts[0].len() != 40
        || !parts[0].chars().all(|c| c.is_ascii_hexdigit())
    {
        return Err("Unconfirmed current main".to_string());
    }
    Ok(parts[0].to_string())
}

pub(super) fn port_reload(port: &dyn SystemPort) -> Result<(), String> {
    port.call(
        &strings(&["/usr/bin/systemctl", "daemon-reload"]),
        30.0,
        None,
    )?;
    Ok(())
}

pub(super) fn port_restart(port: &dyn SystemPort) -> Result<(), String> {
    port.call(
        &strings(&["/usr/bin/systemctl", "restart", UNIT]),
        90.0,
        None,
    )?;
    Ok(())
}

pub(super) fn port_restart_pending(port: &dyn SystemPort) -> Result<bool, String> {
    let value = port.show("Job")?;
    if value.is_empty() || value == "0" {
        return Ok(false);
    }
    if !value.chars().all(|c| c.is_ascii_digit()) || value.starts_with('0') {
        return Err("Unknown portal job schema".to_string());
    }
    Ok(true)
}

pub(super) fn port_ensure_entry_bridge(port: &dyn SystemPort) -> Result<(), String> {
    let property = |unit: &str, key: &str| -> Result<String, String> {
        let raw = port.call(
            &strings(&["/usr/bin/systemctl", "show", unit, "-p", key, "--value"]),
            30.0,
            None,
        )?;
        Ok(String::from_utf8_lossy(&raw).trim().to_string())
    };
    let command = property(ENTRY_UNIT, "ExecStart")?;
    let inner = command
        .strip_prefix("{ path=")
        .ok_or("Entry bridge escaped the fixed portal boundary")?;
    let (path, rest) = inner
        .split_once(" ; argv[]=")
        .ok_or("Entry bridge escaped the fixed portal boundary")?;
    let (argv_text, _) = rest
        .split_once(" ; ignore_errors=")
        .ok_or("Entry bridge escaped the fixed portal boundary")?;
    let argv = shell_split(argv_text)?;
    if !matches!(
        path,
        "/lib/systemd/systemd-socket-proxyd" | "/usr/lib/systemd/systemd-socket-proxyd"
    ) || argv.len() != 2
        || argv[0] != path
        || argv[1] != "127.0.0.1:8788"
        || property(ENTRY_SOCKET, "Listen")? != "127.0.0.1:8090 (Stream)"
        || property(ENTRY_SOCKET, "Triggers")? != ENTRY_UNIT
        || property(ENTRY_SOCKET, "ActiveState")? != "active"
    {
        return Err("Entry bridge escaped the fixed portal boundary".to_string());
    }
    let active = property(ENTRY_UNIT, "ActiveState")?;
    if matches!(active.as_str(), "inactive" | "failed") {
        port.call(
            &strings(&["/usr/bin/systemctl", "start", ENTRY_UNIT]),
            30.0,
            None,
        )?;
    } else if !matches!(active.as_str(), "active" | "activating") {
        return Err("Entry bridge is not ready for recovery".to_string());
    }
    Ok(())
}

pub(super) fn port_candidate_start(
    port: &dyn SystemPort,
    config: &ActorConfig,
    release_id: &str,
    binary: &Path,
    candidate_config: &Path,
) -> Result<(), String> {
    let unit = format!("forge-portal-candidate-{release_id}");
    let argv = strings(&["/usr/bin/systemd-run", "--collect"])
        .into_iter()
        .chain([
            format!("--unit={unit}"),
            "--property=Type=simple".to_string(),
            format!("--property=User={}", config.web_user),
            format!("--property=Group={}", config.web_group),
            "--property=NoNewPrivileges=yes".to_string(),
            "--property=ProtectSystem=strict".to_string(),
            "--property=PrivateTmp=yes".to_string(),
            "--property=RestrictAddressFamilies=AF_UNIX AF_INET".to_string(),
            "--property=IPAddressDeny=any".to_string(),
            "--property=IPAddressAllow=localhost".to_string(),
            "--property=CapabilityBoundingSet=".to_string(),
            "--property=RuntimeMaxSec=180".to_string(),
            "--property=TimeoutStopSec=10".to_string(),
            "--property=KillMode=control-group".to_string(),
            binary.to_string_lossy().into_owned(),
            "serve".to_string(),
            "--config".to_string(),
            candidate_config.to_string_lossy().into_owned(),
        ])
        .collect::<Vec<_>>();
    port.call(&argv, 30.0, None)?;
    Ok(())
}

pub(super) fn port_candidate_stop(port: &dyn SystemPort, release_id: &str) -> Result<(), String> {
    let unit = format!("forge-portal-candidate-{release_id}.service");
    match port.call(&strings(&["/usr/bin/systemctl", "stop", &unit]), 30.0, None) {
        Ok(_) => Ok(()),
        Err(_) => {
            let observed = port.call(
                &strings(&[
                    "/usr/bin/systemctl",
                    "show",
                    &unit,
                    "-p",
                    "LoadState",
                    "-p",
                    "MainPID",
                ]),
                30.0,
                None,
            )?;
            let observed_text = String::from_utf8_lossy(&observed).into_owned();
            let lines: std::collections::BTreeSet<&str> = observed_text.lines().collect();
            if lines.contains("LoadState=not-found") && lines.contains("MainPID=0") {
                Ok(())
            } else {
                Err("Candidate stop could not be confirmed".to_string())
            }
        }
    }
}

/// shlex.split for the systemd ExecStart argv rendering (plain
/// whitespace + quote handling; the values are Root-owned).
pub fn shell_split(text: &str) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut in_token = false;
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match c {
            c if c.is_whitespace() => {
                if in_token {
                    out.push(std::mem::take(&mut current));
                    in_token = false;
                }
            }
            '\'' | '"' => {
                in_token = true;
                let mut closed = false;
                for inner in chars.by_ref() {
                    if inner == c {
                        closed = true;
                        break;
                    }
                    current.push(inner);
                }
                if !closed {
                    return Err("Unknown service command schema".to_string());
                }
            }
            '\\' => {
                in_token = true;
                if let Some(next) = chars.next() {
                    current.push(next);
                }
            }
            _ => {
                in_token = true;
                current.push(c);
            }
        }
    }
    if in_token {
        out.push(current);
    }
    Ok(out)
}
