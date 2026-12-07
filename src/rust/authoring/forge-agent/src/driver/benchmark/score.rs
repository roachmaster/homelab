//! Score one model response against a fixture case.

use std::path::Path;
use std::time::Instant;

use forge_core::io_client::IoClient;
use serde_json::{json, Map, Value};

use super::cases::Case;
use super::error::ForgeError;
use super::forge::Forge;
use super::runtime::RuntimeRequest;
use crate::driver::command_policy::{execute, parse_command, ExecuteError};

fn seconds(started: Instant) -> f64 {
    (started.elapsed().as_secs_f64() * 1000.0).round() / 1000.0
}

pub fn score<C>(
    forge: &Forge<C>,
    model: &str,
    case: &Case,
    directory: &Path,
    identity: (u32, u32),
) -> Map<String, Value>
where
    C: IoClient<Request = RuntimeRequest, Response = Value, Error = ForgeError>,
{
    let mut row = Map::new();
    row.insert("model".to_string(), json!(model));
    row.insert("case".to_string(), json!(case.id));
    row.insert("expected_stdout".to_string(), json!(case.stdout));
    let started = Instant::now();
    let (content, finish, usage) = match forge.generate(model, case) {
        Ok(result) => result,
        Err(error) => {
            row.insert("result".to_string(), json!("adapter_error"));
            row.insert("error".to_string(), json!(error.0));
            row.insert("seconds".to_string(), json!(seconds(started)));
            return row;
        }
    };
    row.insert("seconds".to_string(), json!(seconds(started)));
    row.insert(
        "finish_reason".to_string(),
        finish.clone().map(Value::String).unwrap_or(Value::Null),
    );
    row.insert("usage".to_string(), usage);
    let content = match content {
        Some(content) if !content.trim().is_empty() && finish.as_deref() == Some("stop") => content,
        _ => {
            row.insert("result".to_string(), json!("format_error"));
            return row;
        }
    };
    let command = content.trim().to_string();
    row.insert(
        "command".to_string(),
        json!(command.chars().take(512).collect::<String>()),
    );
    if command.lines().count() != 1 || command.starts_with("```") {
        row.insert("result".to_string(), json!("format_error"));
        return row;
    }
    let file_names: Vec<String> = case.files.keys().cloned().collect();
    let commands = match parse_command(&command, &file_names) {
        Ok(commands) => commands,
        Err(error) => {
            row.insert("result".to_string(), json!("policy_rejected"));
            row.insert("error".to_string(), json!(error.0));
            return row;
        }
    };
    match execute(&commands, &directory.join(&case.id), identity.0, identity.1) {
        Err(ExecuteError::Timeout) => {
            row.insert("result".to_string(), json!("command_timeout"));
            row
        }
        Err(ExecuteError::Io(error)) => {
            row.insert("result".to_string(), json!("command_failed"));
            row.insert("error".to_string(), json!(error.to_string()));
            row
        }
        Ok((status, stdout, stderr)) => {
            let result = if status != 0 {
                "command_failed"
            } else if stdout == case.stdout {
                "passed"
            } else {
                "wrong_output"
            };
            row.insert("result".to_string(), json!(result));
            row.insert("status".to_string(), json!(status));
            row.insert("stdout".to_string(), json!(stdout));
            row.insert("stderr".to_string(), json!(stderr));
            row
        }
    }
}
