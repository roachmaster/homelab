use proc_macro2::Span;
use std::path::{Path, PathBuf};

pub(super) fn read_utf8(
    root: &Path,
    rel: &str,
    span: Span,
) -> Result<(String, String), (Span, String)> {
    let full = root.join(rel);
    let abs = full
        .to_str()
        .ok_or_else(|| (span, format!("{rel}: resolved path is not valid UTF-8")))?;
    let contents = std::fs::read_to_string(&full)
        .map_err(|e| (span, format!("{rel}: failed to read file: {e}")))?;
    Ok((abs.to_string(), contents))
}

pub(super) fn find_workspace_root() -> Result<PathBuf, String> {
    let manifest_dir = std::env::var("CARGO_MANIFEST_DIR")
        .map_err(|e| format!("failed to read CARGO_MANIFEST_DIR: {e}"))?;
    let mut cur = Some(Path::new(&manifest_dir));
    while let Some(dir) = cur {
        let cargo_toml = dir.join("Cargo.toml");
        if cargo_toml.is_file() {
            let contents = std::fs::read_to_string(&cargo_toml)
                .map_err(|e| format!("{}: failed to read: {e}", cargo_toml.display()))?;
            if has_workspace_table(&contents) {
                return Ok(dir.to_path_buf());
            }
        }
        cur = dir.parent();
    }
    Err(format!(
        "could not locate workspace Cargo.toml with [workspace] above CARGO_MANIFEST_DIR ({manifest_dir})"
    ))
}

fn has_workspace_table(toml: &str) -> bool {
    toml.lines().any(|raw| {
        let line = raw.trim();
        line == "[workspace]" || line.starts_with("[workspace.")
    })
}
