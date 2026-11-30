use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

use super::*;

/// `([A-Za-z][A-Za-z0-9-]*)\s*=\s*(.*?)\s*` over the whole line.
pub(super) fn parse_assignment(line: &str) -> Option<(String, String)> {
    let (key, value) = line.split_once('=')?;
    let key = key.trim();
    let mut chars = key.chars();
    if !chars
        .next()
        .map(|c| c.is_ascii_alphabetic())
        .unwrap_or(false)
        || !chars.all(|c| c.is_ascii_alphanumeric() || c == '-')
    {
        return None;
    }
    Some((key.to_string(), value.trim().to_string()))
}

/// Type-strict JSON equality (work_grok_acp._same_json): canonical
/// text with sorted keys - serde_json's Map is already key-ordered,
/// and its number rendering keeps 1 and 1.0 (and true and 1) apart,
/// exactly as Python's json.dumps comparison does.
pub(super) fn same_json(left: &Value, right: &Value) -> bool {
    match (serde_json::to_string(left), serde_json::to_string(right)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

/// PurePosixPath parts: empty and '.' components drop out.
pub(super) fn posix_parts(path: &str) -> Vec<&str> {
    path.split('/')
        .filter(|part| !part.is_empty() && *part != ".")
        .collect()
}

/// PurePosixPath str() form for a path whose parts contain no '..'.
pub(super) fn posix_normalize(path: &str) -> String {
    let parts = posix_parts(path);
    if path.starts_with('/') {
        format!("/{}", parts.join("/"))
    } else {
        parts.join("/")
    }
}

/// work_grok_acp._descriptor_path: a vendor descriptor path is only
/// ever a workspace path, the workspace root, or one of this
/// invocation's exact note paths.
pub(super) fn descriptor_path(raw: Option<&Value>, allowed_notes: &[String]) -> Option<String> {
    let raw = raw.and_then(|v| v.as_str())?;
    if raw.is_empty() || raw.chars().count() > 4096 || raw.contains('\0') {
        return None;
    }
    if posix_parts(raw).contains(&"..") {
        return None;
    }
    let absolute = if raw.starts_with('/') {
        posix_normalize(raw)
    } else {
        posix_normalize(&format!("{WORKSPACE}/{raw}"))
    };
    if absolute == WORKSPACE
        || absolute.starts_with(&format!("{WORKSPACE}/"))
        || allowed_notes.iter().any(|note| note == &absolute)
    {
        Some(absolute)
    } else {
        None
    }
}

pub(super) const NATIVE_TOOL_KEYS: [&str; 7] = [
    "namespace",
    "name",
    "version",
    "kind",
    "label",
    "read_only",
    "input",
];

/// work_grok_acp._native_metadata: the frozen core of a native tool
/// descriptor ({namespace, name, version}), or None when the block
/// is not a well-formed v1 descriptor.
pub(super) fn native_metadata(block: Option<&Value>) -> Option<Map<String, Value>> {
    let block = block.and_then(|v| v.as_object())?;
    if !["namespace", "name", "version"]
        .iter()
        .all(|key| block.contains_key(*key))
        || !block
            .keys()
            .all(|key| NATIVE_TOOL_KEYS.contains(&key.as_str()))
    {
        return None;
    }
    let version = block.get("version")?;
    if version.as_i64() != Some(1) || version.is_f64() {
        return None;
    }
    for key in ["namespace", "name", "kind", "label"] {
        if let Some(value) = block.get(key) {
            let text = value.as_str()?;
            if text.is_empty()
                || text.chars().count() > 128
                || text.chars().any(|c| (c as u32) < 32)
            {
                return None;
            }
        }
    }
    if let Some(read_only) = block.get("read_only") {
        if !read_only.is_boolean() {
            return None;
        }
    }
    let mut core = Map::new();
    for key in ["namespace", "name", "version"] {
        core.insert(key.to_string(), block[key].clone());
    }
    Some(core)
}

/// work_grok_acp._descriptor_matches: a complete vendor descriptor
/// proves the captured arguments only when it reconstructs them
/// exactly (paths normalized through descriptor_path). The
/// descriptor is never substituted into the authoritative rawInput.
pub(super) fn descriptor_matches(
    block: &Map<String, Value>,
    raw: &Map<String, Value>,
    allowed_notes: &[String],
) -> bool {
    let Some(input) = block.get("input") else {
        return true;
    };
    let Some(value) = input.as_object() else {
        return false;
    };
    let raw_value = Value::Object(raw.clone());
    match block.get("name").and_then(|v| v.as_str()) {
        Some("read_file") => {
            let Some(normalized) = descriptor_path(raw.get("target_file"), allowed_notes) else {
                return false;
            };
            let mut expected = Map::new();
            expected.insert("path".to_string(), Value::String(normalized));
            for key in ["offset", "limit"] {
                if let Some(part) = raw.get(key) {
                    expected.insert(key.to_string(), part.clone());
                }
            }
            same_json(&Value::Object(value.clone()), &Value::Object(expected))
        }
        Some("list_dir") => {
            let Some(normalized) = descriptor_path(raw.get("target_directory"), allowed_notes)
            else {
                return false;
            };
            value.len() == 1
                && value.get("directory").and_then(|v| v.as_str()) == Some(normalized.as_str())
        }
        Some("grep") => {
            if !raw.get("pattern").map(|v| v.is_string()).unwrap_or(false) {
                return false;
            }
            let mut expected = Map::new();
            expected.insert("pattern".to_string(), raw["pattern"].clone());
            if let Some(path) = raw.get("path") {
                if !path.is_null() {
                    let Some(normalized) = descriptor_path(Some(path), allowed_notes) else {
                        return false;
                    };
                    expected.insert("path".to_string(), Value::String(normalized));
                }
            }
            same_json(&Value::Object(value.clone()), &Value::Object(expected))
        }
        Some("run_terminal_command") => {
            let keys: std::collections::HashSet<&str> = value.keys().map(|k| k.as_str()).collect();
            keys == raw.keys().map(|k| k.as_str()).collect()
                && keys
                    .iter()
                    .all(|key| matches!(*key, "command" | "description"))
                && value
                    .get("command")
                    .and_then(|v| v.as_str())
                    .map(|command| !command.is_empty() && command.chars().count() <= 16384)
                    .unwrap_or(false)
                && value.values().all(|v| v.is_string())
                && same_json(&Value::Object(value.clone()), &raw_value)
        }
        Some("write") | Some("search_replace") => {
            same_json(&Value::Object(value.clone()), &raw_value)
        }
        _ => false,
    }
}

/// work_grok_acp.same_tool_identity: progress annotations never
/// replace captured arguments or tool identity. Only the frozen
/// native core (namespace, name, version) may be restated.
pub fn same_tool_identity(previous: &Value, current: &Value) -> bool {
    if current.get("toolCallId") != previous.get("toolCallId") {
        return false;
    }
    let empty = Map::new();
    let (Some(original_meta), Some(meta)) = (
        match previous.get("_meta") {
            None => Some(&empty),
            Some(value) => value.as_object(),
        },
        match current.get("_meta") {
            None => Some(&empty),
            Some(value) => value.as_object(),
        },
    ) else {
        return false;
    };
    let core = native_metadata(original_meta.get("x.ai/tool"));
    let Some(value) = meta.get("x.ai/tool") else {
        return true;
    };
    let Some(value) = value.as_object() else {
        return false;
    };
    let Some(core) = core else {
        return false;
    };
    core.iter().all(|(key, expected)| {
        value
            .get(key)
            .map(|v| same_json(v, expected))
            .unwrap_or(true)
    })
}

/// work_grok_acp.same_tool_input: affirmative permission proof,
/// independent of discarded progress data. Full current args must
/// match the captured args, or use one of the observed tagged
/// equivalents. A complete known vendor descriptor can also prove
/// the original args. Missing/unknown/contradictory proof grants
/// no permission.
pub fn same_tool_input(previous: &Value, current: &Value, allowed_notes: &[String]) -> bool {
    if !same_tool_identity(previous, current) {
        return false;
    }
    let empty = Map::new();
    let meta = current
        .get("_meta")
        .and_then(|v| v.as_object())
        .unwrap_or(&empty);
    if !meta
        .keys()
        .all(|key| matches!(key.as_str(), "x.ai/tool" | "toolNotRun"))
    {
        return false;
    }
    let original = previous
        .get("_meta")
        .and_then(|v| v.as_object())
        .and_then(|meta| meta.get("x.ai/tool"))
        .and_then(|v| v.as_object());
    let raw = previous.get("rawInput").and_then(|v| v.as_object());
    let (Some(original), Some(raw)) = (original, raw) else {
        return false;
    };
    let augmented = meta.get("x.ai/tool").filter(|v| !v.is_null());
    if let Some(augmented) = augmented {
        let Some(augmented) = augmented.as_object() else {
            return false;
        };
        if !augmented
            .keys()
            .all(|key| NATIVE_TOOL_KEYS.contains(&key.as_str()))
        {
            return false;
        }
    }
    let augmented = augmented.and_then(|v| v.as_object());
    let with_input = |augmented: &Map<String, Value>| {
        let mut block = original.clone();
        block.insert("input".to_string(), augmented["input"].clone());
        descriptor_matches(&block, raw, allowed_notes)
    };
    if current.get("rawInput").is_none() {
        let Some(augmented) = augmented else {
            return false;
        };
        if !augmented.contains_key("input") {
            return false;
        }
        let complete: &[&str] = match original.get("name").and_then(|v| v.as_str()) {
            Some("read_file") => &["target_file", "offset", "limit"],
            Some("list_dir") => &["target_directory"],
            Some("grep") => &["pattern", "path"],
            Some("run_terminal_command") => &["command", "description"],
            Some("write") => &["file_path", "target_file", "path", "contents", "content"],
            Some("search_replace") => &[
                "file_path",
                "target_file",
                "path",
                "old_string",
                "new_string",
                "replace_all",
            ],
            _ => return false,
        };
        return raw.keys().all(|key| complete.contains(&key.as_str())) && with_input(augmented);
    }
    let tagged = &current["rawInput"];
    if same_json(tagged, &Value::Object(raw.clone())) {
        return match augmented {
            Some(augmented) if augmented.contains_key("input") => with_input(augmented),
            _ => true,
        };
    }
    let Some(tagged) = tagged.as_object() else {
        return false;
    };
    let (variant, defaults): (&str, Vec<(&str, Value)>) =
        match original.get("name").and_then(|v| v.as_str()) {
            Some("read_file") => ("ReadFile", Vec::new()),
            Some("list_dir") => ("ListDir", Vec::new()),
            Some("run_terminal_command") => ("Bash", vec![("is_background", Value::Bool(false))]),
            Some("grep") => (
                "Grep",
                vec![
                    ("-i", Value::Bool(false)),
                    ("type", Value::Null),
                    ("multiline", Value::Bool(false)),
                    ("path", Value::Null),
                    ("glob", Value::Null),
                ],
            ),
            _ => return false,
        };
    let mut additions: Vec<(&str, Value)> = vec![("variant", Value::String(variant.to_string()))];
    additions.extend(defaults);
    let additions: Vec<(&str, Value)> = additions
        .into_iter()
        .filter(|(key, _)| !raw.contains_key(*key))
        .collect();
    let expected_keys: std::collections::HashSet<&str> = raw
        .keys()
        .map(|k| k.as_str())
        .chain(additions.iter().map(|(key, _)| *key))
        .collect();
    if tagged
        .keys()
        .map(|k| k.as_str())
        .collect::<std::collections::HashSet<&str>>()
        != expected_keys
    {
        return false;
    }
    if !additions.iter().all(|(key, value)| {
        tagged
            .get(*key)
            .map(|v| same_json(v, value))
            .unwrap_or(false)
    }) {
        return false;
    }
    let normalized: Map<String, Value> = tagged
        .iter()
        .filter(|(key, _)| !additions.iter().any(|(added, _)| *added == key.as_str()))
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();
    same_json(&Value::Object(normalized), &Value::Object(raw.clone()))
        && match augmented {
            Some(augmented) if augmented.contains_key("input") => with_input(augmented),
            _ => true,
        }
}

/// Explicit parent-side read-only path proof; never expose the auth
/// root (work_grok_acp.NativePaths). Symlinks are rejected in every
/// component (including broken links). The OS sandbox remains the
/// authority against races and native tools that violate requests.
#[derive(Debug, Clone, PartialEq)]
pub struct NativePaths {
    pub workspace: PathBuf,
    pub notes: Vec<(String, PathBuf)>,
    pub git_configs: Vec<PathBuf>,
}

impl NativePaths {
    pub(super) fn new(
        workspace: PathBuf,
        notes: Vec<(String, PathBuf)>,
        git_configs: Vec<PathBuf>,
    ) -> NativePaths {
        NativePaths {
            workspace,
            notes,
            git_configs,
        }
    }

    pub(super) fn directory_chain(path: &Path) -> bool {
        if !path.is_absolute() {
            return false;
        }
        path.ancestors().all(|parent| {
            std::fs::symlink_metadata(parent)
                .map(|info| info.file_type().is_dir())
                .unwrap_or(false)
        })
    }

    pub(super) fn git_allows(&self) -> bool {
        // Reads of built-ins can execute configured fsmonitor/diff
        // helpers. No Git subprocess is launched to prove a command
        // safe.
        for path in &self.git_configs {
            let Some(parent) = path.parent() else {
                return false;
            };
            if !Self::directory_chain(parent) {
                return false;
            }
            let info = match std::fs::symlink_metadata(path) {
                Ok(info) => info,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(_) => return false,
            };
            if !info.file_type().is_file() || info.len() > 65536 {
                return false;
            }
            let content = match std::fs::read_to_string(path) {
                Ok(content) => content,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(_) => return false,
            };
            if !harmless_git_config(&content) {
                return false;
            }
        }
        true
    }

    pub(super) fn allows(&self, value: &Value, write: bool) -> bool {
        let Some(value) = value.as_str() else {
            return false;
        };
        if value.is_empty() || value.chars().count() > 4096 || value.contains('\x00') {
            return false;
        }
        let components: Vec<&str> = value
            .split('/')
            .filter(|part| !part.is_empty() && *part != ".")
            .collect();
        if components.contains(&"..") {
            return false;
        }
        let base: Vec<&str> = WORKSPACE.split('/').filter(|p| !p.is_empty()).collect();
        let absolute: Vec<&str> = if value.starts_with('/') {
            components.clone()
        } else {
            base.iter().chain(components.iter()).cloned().collect()
        };
        let (root, parts): (PathBuf, Vec<String>) = if absolute == base
            || (absolute.len() > base.len() && absolute[..base.len()] == base[..])
        {
            let relative = &absolute[base.len()..];
            if relative
                .iter()
                .any(|p| matches!(*p, ".git" | ".grok" | ".claude" | ".cursor" | ".envrc"))
            {
                return false;
            }
            (
                self.workspace.clone(),
                relative.iter().map(|p| p.to_string()).collect(),
            )
        } else {
            if write {
                return false;
            }
            let normalized = format!("/{}", absolute.join("/"));
            let Some(host) = self
                .notes
                .iter()
                .find(|(child, _)| *child == normalized)
                .map(|(_, host)| host)
            else {
                return false;
            };
            let (Some(parent), Some(name)) = (host.parent(), host.file_name()) else {
                return false;
            };
            (
                parent.to_path_buf(),
                vec![name.to_string_lossy().into_owned()],
            )
        };
        if !Self::directory_chain(&root) {
            return false;
        }
        let mut current = root;
        for (index, part) in parts.iter().enumerate() {
            current = current.join(part);
            let info = match std::fs::symlink_metadata(&current) {
                Ok(info) => info,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => return write,
                Err(_) => return false,
            };
            let kind = info.file_type();
            if kind.is_symlink() || !(kind.is_dir() || kind.is_file()) {
                return false;
            }
            if index + 1 < parts.len() && !kind.is_dir() {
                return false;
            }
        }
        true
    }
}
