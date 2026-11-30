use super::*;
use crate::boot::memory::MemoryRepoFs;

#[test]
fn empty_workspace_fails_as_vacuous_scan() {
    let fs = MemoryRepoFs::new();
    let err = check_workspace_imports(&fs, Path::new("/empty")).unwrap_err();
    assert!(err.to_string().contains("vacuous scan"), "got: {err}");
}

#[test]
fn render_template_macro_resolves_direct_and_nested_imports() {
    let fs = MemoryRepoFs::new();
    let root = Path::new("/ws");
    fs.seed(
        root.join("Cargo.toml"),
        b"[workspace]\nmembers = [\"pkg\"]\n".to_vec(),
    );
    fs.seed(
        root.join("pkg/Cargo.toml"),
        b"[package]\nname = \"pkg\"\nversion = \"0.1.0\"\n".to_vec(),
    );
    fs.seed(
        root.join("pkg/src/lib.rs"),
        b"pub mod consumer;\npub mod generated;\n".to_vec(),
    );
    fs.seed(
        root.join("pkg/src/generated.rs"),
        br#"forge_macros::render_template!("a.yaml", "b.tmpl", "c.schema.yaml");"#.to_vec(),
    );
    fs.seed(
        root.join("pkg/src/consumer.rs"),
        b"use crate::generated::Catalog;\nuse crate::generated::StageKey::Running;\n".to_vec(),
    );
    let findings = check_workspace_imports(&fs, root).unwrap();
    let errors: Vec<_> = findings
        .into_iter()
        .filter(|f| f.level == "error")
        .collect();
    assert!(errors.is_empty(), "unexpected import errors: {errors:?}");
}
