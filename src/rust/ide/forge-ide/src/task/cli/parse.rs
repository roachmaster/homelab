use std::{ffi::OsString, path::PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum AstFormat {
    Yaml,
    Json,
}

pub(super) enum Invocation {
    Help,
    Inspect(PathBuf),
    AstGraph { root: PathBuf, format: AstFormat },
}

fn parse_format(value: &OsString) -> Result<AstFormat, String> {
    match value.to_str() {
        Some("yaml") => Ok(AstFormat::Yaml),
        Some("json") => Ok(AstFormat::Json),
        _ => Err("expected --format yaml or --format json".into()),
    }
}

pub(super) fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Invocation, String> {
    let mut args = args.into_iter();
    let mut parts = Vec::new();
    let mut bytes = 0usize;
    for item in args.by_ref().take(5) {
        bytes = bytes.saturating_add(item.as_encoded_bytes().len());
        if bytes > 64 * 1024 {
            return Err("arguments exceed 64 KiB".into());
        }
        parts.push(item);
    }
    if parts.len() > 4 || args.next().is_some() {
        return Err("too many arguments".into());
    }
    match parts.as_slice() {
        [] => Ok(Invocation::Help),
        [one] if one == "--help" || one == "-h" || one == "help" => Ok(Invocation::Help),
        [one, two]
            if ((one == "inspect" || one == "ast-graph")
                && (two == "--help" || two == "-h"))
                || (one == "help" && (two == "inspect" || two == "ast-graph")) =>
        {
            Ok(Invocation::Help)
        }
        [one, root]
            if one == "inspect"
                && !root.is_empty()
                && !root.to_string_lossy().starts_with("--") =>
        {
            Ok(Invocation::Inspect(PathBuf::from(root)))
        }
        [one, root]
            if one == "ast-graph"
                && !root.is_empty()
                && !root.to_string_lossy().starts_with("--") =>
        {
            Ok(Invocation::AstGraph {
                root: PathBuf::from(root),
                format: AstFormat::Yaml,
            })
        }
        [one, flag, fmt, root]
            if one == "ast-graph"
                && flag == "--format"
                && !root.is_empty()
                && !root.to_string_lossy().starts_with("--") =>
        {
            Ok(Invocation::AstGraph {
                root: PathBuf::from(root),
                format: parse_format(fmt)?,
            })
        }
        [one, root, flag, fmt]
            if one == "ast-graph"
                && flag == "--format"
                && !root.is_empty()
                && !root.to_string_lossy().starts_with("--") =>
        {
            Ok(Invocation::AstGraph {
                root: PathBuf::from(root),
                format: parse_format(fmt)?,
            })
        }
        _ => Err(
            "expected inspect ROOT, ast-graph [--format yaml|json] ROOT, or --help; paths are native arguments, not shell commands"
                .into(),
        ),
    }
}
