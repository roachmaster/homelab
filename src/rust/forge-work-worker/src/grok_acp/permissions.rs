use std::collections::HashSet;

use serde_json::{json, Value};

use super::descriptors::*;
use super::*;

pub(super) fn valid_identity(value: &str) -> bool {
    charset(value, 1, 128, |c| {
        c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | ':' | '-')
    })
}

/// `---[A-Z_]{1,24}---`
pub(super) fn echo_marker(value: &str) -> bool {
    value
        .strip_prefix("---")
        .and_then(|rest| rest.strip_suffix("---"))
        .map(|middle| charset(middle, 1, 24, |c| c.is_ascii_uppercase() || c == '_'))
        .unwrap_or(false)
}

/// `-[1-9][0-9]?`
pub(super) fn log_count(value: &str) -> bool {
    let bytes = value.as_bytes();
    (bytes.len() == 2 || bytes.len() == 3)
        && bytes[0] == b'-'
        && (b'1'..=b'9').contains(&bytes[1])
        && (bytes.len() == 2 || bytes[2].is_ascii_digit())
}

/// `test_[a-z0-9_]+\.py`
pub(super) fn test_file(value: &str) -> bool {
    value
        .strip_prefix("test_")
        .and_then(|rest| rest.strip_suffix(".py"))
        .map(|middle| {
            !middle.is_empty()
                && middle
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
        })
        .unwrap_or(false)
}

/// `test_[a-z0-9_]+(?:\.[A-Za-z0-9_]+){0,2}`
pub(super) fn test_target(value: &str) -> bool {
    let mut groups = value.split('.');
    let Some(first) = groups.next() else {
        return false;
    };
    let head = first.strip_prefix("test_").unwrap_or("");
    if head.is_empty()
        || !head
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
    {
        return false;
    }
    let rest: Vec<&str> = groups.collect();
    rest.len() <= 2
        && rest.iter().all(|group| {
            !group.is_empty() && group.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        })
}

/// `[A-Za-z][A-Za-z0-9_]{0,127}`
pub(super) fn cargo_argument(value: &str) -> bool {
    let mut chars = value.chars();
    chars
        .next()
        .map(|c| c.is_ascii_alphabetic())
        .unwrap_or(false)
        && value.chars().count() <= 128
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

pub(super) fn tail_eq(tail: &[String], want: &[&str]) -> bool {
    tail.len() == want.len() && tail.iter().zip(want.iter()).all(|(a, b)| a == b)
}

/// POSIX shlex splitting for the already metacharacter-free command
/// spelling: after the terminal() rejections no backslash, dollar or
/// backtick can remain, so quotes group literally.
pub(super) fn shlex_split(segment: &str) -> Option<Vec<String>> {
    let mut args = Vec::new();
    let mut current = String::new();
    let mut in_token = false;
    let mut chars = segment.chars();
    while let Some(c) = chars.next() {
        match c {
            ' ' | '\t' | '\n' | '\r' => {
                if in_token {
                    args.push(std::mem::take(&mut current));
                    in_token = false;
                }
            }
            '\'' => {
                in_token = true;
                loop {
                    match chars.next() {
                        None => return None,
                        Some('\'') => break,
                        Some(other) => current.push(other),
                    }
                }
            }
            '"' => {
                in_token = true;
                loop {
                    match chars.next() {
                        None => return None,
                        Some('"') => break,
                        Some(other) => current.push(other),
                    }
                }
            }
            other => {
                in_token = true;
                current.push(other);
            }
        }
    }
    if in_token {
        args.push(current);
    }
    Some(args)
}

/// The deny-by-default native permission broker
/// (work_grok_acp.Permissions).
#[derive(Debug)]
pub struct Permissions {
    pub mode: String,
    pub paths: NativePaths,
    pub progress: bool,
}

impl Permissions {
    pub fn new(mode: &str, paths: NativePaths, progress: bool) -> Result<Permissions, String> {
        if !matches!(mode, "plan" | "review" | "implement") {
            return Err("Invalid Grok capability composition".to_string());
        }
        Ok(Permissions {
            mode: mode.to_string(),
            paths,
            progress,
        })
    }

    pub fn terminal(&self, command: Option<&Value>, cwd: Option<&Value>) -> bool {
        let cwd = match cwd {
            None => WORKSPACE,
            Some(value) => match value.as_str() {
                Some(value) => value,
                None => return false,
            },
        };
        if cwd != WORKSPACE {
            return false;
        }
        let Some(command) = command.and_then(|v| v.as_str()) else {
            return false;
        };
        if command.is_empty() || command.chars().count() > 16384 {
            return false;
        }
        // shlex is not a shell parser. Refuse all shell syntax outside
        // the one explicitly supported && sequence, even when quoted.
        // No interpolation.
        let command = command.replace("\\\"", "\"");
        // Reject expansion syntax even inside quotes rather than
        // pretending shlex proves what a shell will execute. Wildcards
        // can become explicit symlink operands which were absent from
        // the admitted argument list.
        if command.chars().any(|c| {
            matches!(
                c,
                '$' | '`'
                    | '\n'
                    | '\r'
                    | ';'
                    | '|'
                    | '<'
                    | '>'
                    | '\\'
                    | '\x00'
                    | '*'
                    | '?'
                    | '['
                    | ']'
                    | '{'
                    | '}'
                    | '~'
                    | '('
                    | ')'
            )
        }) {
            return false;
        }
        let bytes = command.as_bytes();
        if bytes.iter().enumerate().any(|(index, byte)| {
            *byte == b'&'
                && (index == 0 || bytes[index - 1] != b'&')
                && (index + 1 == bytes.len() || bytes[index + 1] != b'&')
        }) {
            return false;
        }
        let mut segments = Vec::new();
        for part in command.split("&&") {
            let Some(args) = shlex_split(part) else {
                return false;
            };
            segments.push(args);
        }
        !segments.is_empty()
            && segments.len() <= 16
            && segments.iter().all(|args| self.command(args))
    }

    pub(super) fn command(&self, args: &[String]) -> bool {
        if args.is_empty() {
            return false;
        }
        if args[0] == "echo" {
            return args.len() == 2 && echo_marker(&args[1]);
        }
        if args[0] == format!("{STATE}/forge-report-progress") {
            return self.progress
                && args.len() == 3
                && matches!(args[1].as_str(), "plan" | "progress")
                && !args[2].is_empty()
                && args[2].len() <= 4096;
        }
        if args[0] == "git" {
            if !self.paths.git_allows() {
                return false;
            }
            let tail = &args[1..];
            let fixed: &[&[&str]] = &[
                &["status"],
                &["status", "--short"],
                &["status", "--short", "--branch"],
                &["branch", "--show-current"],
                &["rev-parse", "HEAD"],
                &["worktree", "list"],
                &["ls-files"],
            ];
            if fixed.iter().any(|want| tail_eq(tail, want)) {
                return true;
            }
            if !tail.is_empty() && tail[0] == "log" {
                return tail.len() <= 5
                    && tail[1..].iter().all(|a| {
                        matches!(a.as_str(), "--oneline" | "--no-decorate" | "HEAD") || log_count(a)
                    });
            }
            if tail_eq(&tail[..tail.len().min(3)], &["grep", "-n", "--"])
                || tail_eq(&tail[..tail.len().min(4)], &["grep", "-n", "-F", "--"])
            {
                let prefix = if tail_eq(&tail[..tail.len().min(4)], &["grep", "-n", "-F", "--"]) {
                    4
                } else {
                    3
                };
                return tail.len() == prefix + 1
                    && !tail[prefix].is_empty()
                    && tail[prefix].chars().count() <= 2048;
            }
            if tail_eq(&tail[..tail.len().min(2)], &["show", "--stat"]) {
                return tail_eq(&tail[2..], &["HEAD"]);
            }
            if !tail.is_empty() && tail[0] == "diff" {
                let rest = &tail[1..];
                return rest.is_empty()
                    || tail_eq(rest, &["--stat"])
                    || tail_eq(rest, &["--name-only"])
                    || tail_eq(rest, &["--check"]);
            }
            return false;
        }
        if args[0] == "rg" {
            if tail_eq(&args[1..], &["--files"]) {
                return true;
            }
            let prefix = if args.len() >= 4 && tail_eq(&args[1..4], &["-n", "-F", "--"]) {
                4
            } else if args.len() >= 3 && tail_eq(&args[1..3], &["-n", "--"]) {
                3
            } else {
                0
            };
            return prefix > 0
                && (args.len() == prefix + 1 || args.len() == prefix + 2)
                && !args[prefix].is_empty()
                && args[prefix].chars().count() <= 2048
                && (args.len() == prefix + 1
                    || self
                        .paths
                        .allows(&json!(args[args.len() - 1].clone()), false));
        }
        if self.mode != "implement" {
            return false;
        }
        if args[0] == "make" {
            return tail_eq(&args[1..], &["ci-preflight"])
                || tail_eq(&args[1..], &["ci"])
                || tail_eq(&args[1..], &["ui-qa"]);
        }
        if args.len() >= 4 && tail_eq(&args[..4], &["python3", "-B", "-m", "unittest"]) {
            if args.len() >= 8
                && tail_eq(
                    &args[4..8],
                    &[
                        "discover",
                        "-s",
                        "deploy/mission-control/agent-runner",
                        "-p",
                    ],
                )
            {
                return (args.len() == 9 || args.len() == 10)
                    && test_file(&args[8])
                    && (args.len() == 9 || matches!(args[9].as_str(), "-q" | "-v"));
            }
            return args.len() > 4
                && args.len() <= 20
                && args[4..]
                    .iter()
                    .all(|a| matches!(a.as_str(), "-q" | "-v") || test_target(a));
        }
        if args.len() >= 2 && tail_eq(&args[..2], &["python3", "-B"]) {
            return tail_eq(
                &args[2..],
                &[
                    "deploy/mission-control/backend-suites.py",
                    "--scope",
                    "branch",
                ],
            );
        }
        // Explicit compiler/test commands only, no arbitrary scripts,
        // shell, package installation, network/publishing or
        // user-provided executables.
        if args[0] == "cargo" && args.len() >= 2 {
            return matches!(
                args[1].as_str(),
                "check" | "build" | "test" | "clippy" | "fmt"
            ) && args.len() <= 16
                && args[2..].iter().all(|a| {
                    matches!(
                        a.as_str(),
                        "--workspace"
                            | "--all-targets"
                            | "--all-features"
                            | "--locked"
                            | "--offline"
                            | "--release"
                            | "--check"
                            | "--all"
                            | "--"
                            | "--nocapture"
                            | "--exact"
                    ) || cargo_argument(a)
                });
        }
        false
    }

    pub fn admit(&self, tool: &Value) -> bool {
        let Some(tool) = tool.as_object() else {
            return false;
        };
        let native = tool
            .get("_meta")
            .and_then(|meta| meta.as_object())
            .and_then(|meta| meta.get("x.ai/tool"))
            .and_then(|native| native.as_object());
        let name = native.and_then(|native| {
            if native.get("namespace").and_then(|v| v.as_str()) == Some("grok_build")
                && native.get("version").and_then(|v| v.as_i64()) == Some(1)
            {
                native.get("name").and_then(|v| v.as_str())
            } else {
                None
            }
        });
        let Some(name) = name else {
            return false;
        };
        let Some(raw) = tool.get("rawInput").and_then(|v| v.as_object()) else {
            return false;
        };
        if name == "run_terminal_command" {
            let fields: HashSet<&str> = [
                "command",
                "cwd",
                "timeout_ms",
                "max_output_chars",
                "description",
            ]
            .into_iter()
            .collect();
            return raw.keys().all(|key| fields.contains(key.as_str()))
                && self.terminal(raw.get("command"), raw.get("cwd"));
        }
        if matches!(
            name,
            "read_file" | "list_dir" | "grep" | "write" | "search_replace"
        ) {
            let write = matches!(name, "write" | "search_replace");
            if write && self.mode != "implement" {
                return false;
            }
            let fields: &[&str] = match name {
                "read_file" => &["target_file", "offset", "limit"],
                "list_dir" => &["target_directory", "relative_workspace_path", "path"],
                "grep" => &[
                    "pattern",
                    "path",
                    "glob",
                    "head_limit",
                    "-A",
                    "-i",
                    "type",
                    "multiline",
                    "include_pattern",
                    "exclude_pattern",
                    "case_sensitive",
                ],
                "write" => &["file_path", "target_file", "path", "contents", "content"],
                _ => &[
                    "file_path",
                    "target_file",
                    "path",
                    "old_string",
                    "new_string",
                    "replace_all",
                ],
            };
            if !raw.keys().all(|key| fields.contains(&key.as_str())) {
                return false;
            }
            let pathfields: Vec<&str> = [
                "target_file",
                "target_directory",
                "relative_workspace_path",
                "file_path",
                "path",
            ]
            .into_iter()
            .filter(|key| raw.contains_key(*key))
            .collect();
            // A grep with no path (or an explicit null path) reads the
            // workspace itself; every other call names exactly one.
            let path: Value = if name == "grep"
                && (pathfields.is_empty() || pathfields == ["path"] && raw["path"].is_null())
            {
                Value::String(WORKSPACE.to_string())
            } else if pathfields.len() == 1 {
                raw[pathfields[0]].clone()
            } else {
                return false;
            };
            if name == "grep" {
                let pattern = raw.get("pattern").and_then(|v| v.as_str());
                if !pattern
                    .map(|p| !p.is_empty() && p.chars().count() <= 8192)
                    .unwrap_or(false)
                {
                    return false;
                }
                for key in ["-i", "multiline", "case_sensitive"] {
                    if let Some(value) = raw.get(key) {
                        if !value.is_boolean() {
                            return false;
                        }
                    }
                }
                for (key, minimum, maximum) in [("head_limit", 1i64, 10000i64), ("-A", 0, 4096)] {
                    if let Some(value) = raw.get(key) {
                        if value
                            .as_i64()
                            .map(|n| !(minimum..=maximum).contains(&n))
                            .unwrap_or(true)
                            || value.is_f64()
                        {
                            return false;
                        }
                    }
                }
                if let Some(kind) = raw.get("type") {
                    if !kind.is_null() {
                        let Some(kind) = kind.as_str() else {
                            return false;
                        };
                        if kind.is_empty()
                            || kind.chars().count() > 64
                            || !kind
                                .chars()
                                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
                        {
                            return false;
                        }
                    }
                }
            }
            for key in ["include_pattern", "exclude_pattern", "glob"] {
                if name == "grep"
                    && key == "glob"
                    && raw.get(key).map(|v| v.is_null()).unwrap_or(false)
                {
                    continue;
                }
                let pattern = raw
                    .get(key)
                    .cloned()
                    .unwrap_or(Value::String(String::new()));
                let Some(pattern) = pattern.as_str() else {
                    return false;
                };
                if pattern.chars().count() > 4096
                    || pattern.starts_with('/')
                    || pattern
                        .split('/')
                        .filter(|part| !part.is_empty() && *part != ".")
                        .any(|part| part == "..")
                {
                    return false;
                }
            }
            return self.paths.allows(&path, write);
        }
        false
    }
}
