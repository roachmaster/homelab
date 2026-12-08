use proc_macro2::Span;
use std::collections::BTreeMap;
use std::io::ErrorKind;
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

pub(super) struct TemplateWorkspace {
    pub root: PathBuf,
    pub index: Option<String>,
}

pub(super) fn template_workspace(manifest_dir: &Path) -> Result<TemplateWorkspace, String> {
    for dir in manifest_dir.ancestors() {
        let cargo_toml = dir.join("Cargo.toml");
        match std::fs::read_to_string(&cargo_toml) {
            Ok(contents) if has_workspace_table(&contents) => return resolve_workspace(dir),
            Ok(_) => {}
            Err(err) if err.kind() == ErrorKind::NotFound => {}
            Err(err) => return Err(format!("{}: failed to read: {err}", cargo_toml.display())),
        }
    }
    Err(format!(
        "could not locate workspace Cargo.toml with [workspace] above CARGO_MANIFEST_DIR ({})",
        manifest_dir.display()
    ))
}

fn resolve_workspace(dir: &Path) -> Result<TemplateWorkspace, String> {
    let mut workspace = TemplateWorkspace {
        root: dir.to_owned(),
        index: None,
    };
    // Only direct children of the index can be shipping peers. A nested Cargo
    // workspace (including trybuild's) keeps its own templates.
    let Some(parent) = dir.parent() else {
        return Ok(workspace);
    };
    let index = parent.join("workspaces.yaml");
    let text = match std::fs::read_to_string(&index) {
        Ok(text) => text,
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(workspace),
        Err(err) => return Err(format!("{}: failed to read: {err}", index.display())),
    };
    let entries: BTreeMap<String, Vec<String>> = serde_yaml_ng::from_str(&text)
        .map_err(|err| format!("{}: invalid workspace index: {err}", index.display()))?;
    let names = entries
        .get("workspaces")
        .ok_or_else(|| format!("{}: missing workspaces list", index.display()))?;
    if names
        .iter()
        .any(|name| Some(name.as_ref()) == dir.file_name())
    {
        workspace.root = parent.to_owned();
    }
    workspace.index = Some(
        index
            .into_os_string()
            .into_string()
            .map_err(|path| format!("{path:?}: workspace index path is not valid UTF-8"))?,
    );
    Ok(workspace)
}

fn has_workspace_table(toml: &str) -> bool {
    toml.lines().any(|raw| {
        let line = raw.trim();
        line == "[workspace]" || line.starts_with("[workspace.")
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn only_indexed_peer_workspaces_share_the_shipping_template_root() {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root =
            std::env::temp_dir().join(format!("forge-macros-{}-{unique}", std::process::id()));
        let member = root.join("ide/forge-ide");
        fs::create_dir_all(&member).unwrap();
        fs::write(root.join("workspaces.yaml"), "workspaces:\n  - ide\n").unwrap();
        fs::write(root.join("Cargo.toml"), "[workspace]\n").unwrap();
        assert_eq!(template_workspace(&member).unwrap().root, root);

        fs::remove_file(root.join("Cargo.toml")).unwrap();
        fs::write(root.join("ide/Cargo.toml"), "[workspace]\n").unwrap();
        let peer = template_workspace(&member).unwrap();
        assert_eq!(peer.root, root);
        assert_eq!(peer.index.as_deref(), root.join("workspaces.yaml").to_str());

        for dir in [root.join("other"), member.join("tests/consumer")] {
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("Cargo.toml"), "[workspace]\n").unwrap();
            assert_eq!(template_workspace(&dir).unwrap().root, dir);
        }
        fs::write(root.join("workspaces.yaml"), "workspaces: false\n").unwrap();
        assert!(
            template_workspace(&member)
                .err()
                .unwrap()
                .contains("invalid workspace index")
        );
        fs::remove_dir_all(root).unwrap();
    }
}
