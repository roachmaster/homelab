//! Selected ACP-v1 transport and deny-by-default native permission
//! broker (work_grok_acp.py).
//!
//! No subprocesses, credentials, session discovery or network effects
//! live here. The existing supervisor owns the process, OS sandbox
//! and credential lifetime.

use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

use crate::cli_argv::{CHILD_STATE, CHILD_WORKSPACE};
use crate::provider_events::GrokEvents;

pub const WORKSPACE: &str = CHILD_WORKSPACE;
pub const STATE: &str = CHILD_STATE;
pub const SELECTION: &str = "acp-constrained-v1";
pub const MAX_FRAME: usize = 1024 * 1024;
pub const MAX_TOTAL: usize = 32 * 1024 * 1024;
// Bare named ask rules are documented to request approval even for
// normally automatic local reads and built-in read-only shell
// handling. No allow rules.
pub const CONFIG_SUFFIX: &str = "\n[permission]\nask = [\"Bash\", \"Read\", \"Edit\", \"Grep\", \"Glob\", \"run_terminal_command\", \"read_file\", \"list_dir\", \"grep\", \"search_replace\", \"write\"]\ndeny = [\"MCPTool(*)\"]\n";

pub const DIRECTION: &str = "Use native read_file/grep/list_dir in the workspace, closed read-only git commands, or the exact forge-report-progress helper. Implementation alone permits workspace edits and bounded build/test commands. Use plain report text. Do not use shell substitutions, glob/brace/tilde expansion, redirections, publishing, network or external tools.";

pub(super) const STOP_REASONS: [&str; 5] = [
    "end_turn",
    "cancelled",
    "max_tokens",
    "max_turn_requests",
    "refusal",
];

pub fn wire(value: &Value) -> Vec<u8> {
    let mut data = serde_json::to_vec(value).unwrap_or_default();
    data.push(b'\n');
    data
}

pub(super) fn counter(value: &Value) -> Option<u128> {
    // Python `type(v) is int` plus 0 <= v <= MAX_COUNTER (10**40 - 1,
    // forty digits; any u64 is inside it, floats and bools are not
    // ints).
    value.as_u64().map(|v| v as u128)
}

/// ACP inputTokens includes cache; emit the existing disjoint end
/// buckets (work_grok_acp.terminal_usage). Missing buckets stay
/// unknown; never subtract inferred zeros or sum step counters.
pub fn terminal_usage(value: Option<&Value>) -> Result<Option<Value>, String> {
    let Some(value) = value else {
        return Ok(None);
    };
    if value.is_null() {
        return Ok(None);
    }
    let map = value.as_object().ok_or("Invalid ACP terminal usage")?;
    let field = |key: &str| -> Result<Option<u128>, String> {
        match map.get(key) {
            None | Some(Value::Null) => Ok(None),
            Some(other) => counter(other)
                .ok_or("Invalid ACP terminal counter".to_string())
                .map(Some),
        }
    };
    let full = field("inputTokens")?;
    let output = field("outputTokens")?;
    let cached = field("cachedReadTokens")?;
    let created = field("cacheCreationTokens")?;
    let total = field("totalTokens")?;
    let uncached = match (full, cached, created) {
        (Some(full), Some(cached), Some(created)) => {
            let value = full as i128 - cached as i128 - created as i128;
            if value < 0 {
                return Err("Invalid ACP cached input".to_string());
            }
            Some(value as u128)
        }
        _ => None,
    };
    if let (Some(full), Some(output), Some(total)) = (full, output, total) {
        if full + output != total {
            return Err("Inconsistent ACP terminal accounting".to_string());
        }
    }
    let number = |value: Option<u128>| match value {
        Some(value) => Value::from(value as u64),
        None => Value::Null,
    };
    let mut buckets = Map::new();
    buckets.insert("input_tokens".to_string(), number(uncached));
    buckets.insert("output_tokens".to_string(), number(output));
    buckets.insert("cache_read_input_tokens".to_string(), number(cached));
    buckets.insert("cache_creation_input_tokens".to_string(), number(created));
    buckets.insert("total_tokens".to_string(), number(total));
    GrokEvents::usage(Some(&Value::Object(buckets)))
}

/// The ACP argv (work_grok_acp.argv): ask every permission through
/// ACP; no Bash/Read/Edit allow rules, yolo, dontAsk, leader, managed
/// MCP or client terminal/filesystem delegation.
pub fn grok_acp_argv(binary: &Path, model: &str, implement: bool) -> Vec<String> {
    let mut tools = "read_file,grep,list_dir,run_terminal_cmd".to_string();
    if implement {
        tools += ",search_replace,write";
    }
    [
        binary.to_string_lossy().into_owned(),
        "--no-auto-update".to_string(),
        "--trust".to_string(),
        "--cwd".to_string(),
        WORKSPACE.to_string(),
        "--no-memory".to_string(),
        "--no-subagents".to_string(),
        "--no-plan".to_string(),
        "--disable-web-search".to_string(),
        "--permission-mode".to_string(),
        "default".to_string(),
        "--tools".to_string(),
        tools,
        "--deny".to_string(),
        "MCPTool(*)".to_string(),
        "--sandbox".to_string(),
        if implement { "workspace" } else { "read-only" }.to_string(),
        "agent".to_string(),
        "--model".to_string(),
        model.to_string(),
        "--no-leader".to_string(),
        "stdio".to_string(),
    ]
    .into_iter()
    .collect()
}

/// The git config paths bound for an acquired isolated worktree
/// (work_grok_acp.git_config_paths). The workspace provider has
/// already proved the git directory belongs to the approved common
/// repository; derive from that proof for both bare feature and
/// legacy .git repositories.
pub fn git_config_paths(git_directory: &Path) -> Result<(PathBuf, PathBuf, PathBuf), String> {
    let parent = git_directory
        .parent()
        .ok_or("ACP requires an acquired isolated worktree")?;
    if parent.file_name().and_then(|n| n.to_str()) != Some("worktrees") {
        return Err("ACP requires an acquired isolated worktree".to_string());
    }
    let common = parent
        .parent()
        .ok_or("ACP requires an acquired isolated worktree")?;
    Ok((
        common.join("config"),
        git_directory.join("config.worktree"),
        PathBuf::from("/etc/gitconfig"),
    ))
}

pub(super) fn charset(value: &str, min: usize, max: usize, allow: fn(char) -> bool) -> bool {
    let count = value.chars().count();
    count >= min && count <= max && value.chars().all(allow)
}

pub(super) fn is_bool_value(value: &str) -> bool {
    matches!(
        value.to_ascii_lowercase().as_str(),
        "true" | "false" | "0" | "1"
    )
}

/// The fetch refspec spelling:
/// `\+?refs/(heads/)?\*:refs/(remotes/<name>/)?\*`.
pub(super) fn harmless_fetch(value: &str) -> bool {
    let value = value.strip_prefix('+').unwrap_or(value);
    let Some(value) = value.strip_prefix("refs/") else {
        return false;
    };
    let value = value.strip_prefix("heads/").unwrap_or(value);
    let Some(value) = value.strip_prefix("*:refs/") else {
        return false;
    };
    let value = match value.strip_prefix("remotes/") {
        Some(rest) => {
            let Some((name, tail)) = rest.split_once('/') else {
                return false;
            };
            if !charset(name, 1, usize::MAX, |c| {
                c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-')
            }) {
                return false;
            }
            tail
        }
        None => value,
    };
    value == "*"
}

/// Closed Git config subset, not a growing list of executable-key
/// guesses (work_grok_acp.harmless_git_config). Ordinary repository
/// identity is allowed. Includes, filters, aliases, signature
/// programs, attribute paths, pagers and unknown syntax fail shut.
/// Inline section+key is valid Git syntax and is parsed explicitly.
pub fn harmless_git_config(content: &str) -> bool {
    if content.contains('\\')
        || content
            .chars()
            .any(|c| (c as u32) < 32 && !matches!(c, '\n' | '\r' | '\t'))
    {
        return false;
    }
    let mut section: Option<String> = None;
    for raw_line in content.lines() {
        let mut line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if line.starts_with('[') {
            let Some((name, subsection, rest)) = parse_section_header(line) else {
                return false;
            };
            if matches!(name.as_str(), "remote" | "branch") != subsection.is_some() {
                return false;
            }
            section = Some(name);
            line = rest;
            if line.is_empty() {
                continue;
            }
        }
        let Some((key, value)) = parse_assignment(line) else {
            return false;
        };
        let Some(current) = section.as_deref() else {
            return false;
        };
        let key = key.to_ascii_lowercase();
        let value = value.as_str();
        let accepted = match current {
            "core" => match key.as_str() {
                "repositoryformatversion" => matches!(value, "0" | "1"),
                "filemode" | "bare" | "logallrefupdates" | "ignorecase" | "precomposeunicode"
                | "symlinks" => is_bool_value(value),
                "fsmonitor" => matches!(value.to_ascii_lowercase().as_str(), "false" | "0"),
                "hookspath" => value == "/dev/null",
                _ => false,
            },
            "extensions" => match key.as_str() {
                "worktreeconfig" => is_bool_value(value),
                "objectformat" => value == "sha1",
                _ => false,
            },
            "remote" => match key.as_str() {
                "url" => charset(value, 1, 4096, |c| {
                    c.is_ascii_alphanumeric()
                        || matches!(c, '@' | ':' | '/' | '.' | '_' | '~' | '+' | '-')
                }),
                "fetch" => harmless_fetch(value),
                "mirror" => is_bool_value(value),
                _ => false,
            },
            "branch" => match key.as_str() {
                "remote" => charset(value, 1, 128, |c| {
                    c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-')
                }),
                "merge" => value
                    .strip_prefix("refs/heads/")
                    .map(|rest| {
                        charset(rest, 1, 128, |c| {
                            c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '/' | '-')
                        })
                    })
                    .unwrap_or(false),
                _ => false,
            },
            _ => false,
        };
        if !accepted {
            return false;
        }
    }
    true
}

/// `\[\s*(core|extensions|remote|branch)(?:\s+"([A-Za-z0-9_./-]+)")?\s*\]`
/// (case-insensitive section name); returns the lowercased name, the
/// subsection, and the unparsed remainder of the line.
pub(super) fn parse_section_header(line: &str) -> Option<(String, Option<String>, &str)> {
    let inner = line.strip_prefix('[')?;
    let inner = inner.trim_start();
    let name_end = inner
        .find(|c: char| !(c.is_ascii_alphanumeric()))
        .unwrap_or(inner.len());
    let name = inner[..name_end].to_ascii_lowercase();
    if !matches!(name.as_str(), "core" | "extensions" | "remote" | "branch") {
        return None;
    }
    let mut rest = inner[name_end..].trim_start();
    let mut subsection = None;
    if let Some(quoted) = rest.strip_prefix('"') {
        let close = quoted.find('"')?;
        let value = &quoted[..close];
        if !charset(value, 1, usize::MAX, |c| {
            c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '/' | '-')
        }) {
            return None;
        }
        subsection = Some(value.to_string());
        rest = quoted[close + 1..].trim_start();
    }
    let rest = rest.strip_prefix(']')?;
    Some((name, subsection, rest.trim()))
}

mod descriptors;
mod permissions;
mod transport;

use descriptors::parse_assignment;

pub use descriptors::{same_tool_identity, same_tool_input, NativePaths};
pub use permissions::Permissions;
pub use transport::{selected_factory, GrokAcpFactory, GrokAcpTransport, GrokTransportFactory};

#[cfg(test)]
mod tests;
