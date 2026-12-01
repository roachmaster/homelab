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

#[test]
fn parse_error_emits_r0_and_cfg_feature_unreachable_pub_triggers_r4() {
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
        b"#[cfg(feature = \"extra\")]\nmod hidden;\nmod broken;\n".to_vec(),
    );
    fs.seed(
        root.join("pkg/src/hidden.rs"),
        b"pub fn unreachable_under_feature() {}\n#[no_mangle]\npub extern \"C\" fn exported_symbol() {}\n".to_vec(),
    );
    fs.seed(
        root.join("pkg/src/broken.rs"),
        b"pub fn unclosed(\n".to_vec(),
    );

    let findings = check_workspace_imports(&fs, root).unwrap();
    assert!(
        findings
            .iter()
            .any(|f| f.rule == "R0" && f.level == "error" && f.file.ends_with("broken.rs")),
        "expected R0 parse error on broken.rs, got: {findings:?}"
    );
    assert!(
        findings.iter().any(|f| f.rule == "R4"
            && f.file.ends_with("hidden.rs")
            && f.message.contains("unreachable_under_feature")),
        "expected R4 warning on cfg(feature)-gated unreachable pub, got: {findings:?}"
    );
    assert!(
        !findings
            .iter()
            .any(|f| f.rule == "R4" && f.message.contains("exported_symbol")),
        "#[no_mangle] FFI export should not trigger R4: {findings:?}"
    );
}

#[test]
fn generic_trybuild_fixtures_with_stderr_are_exempt_while_real_orphans_trigger_r8() {
    let fs = MemoryRepoFs::new();
    let root = Path::new("/ws");
    fs.seed(
        root.join("Cargo.toml"),
        b"[workspace]\nmembers = [\"anycrate\"]\n".to_vec(),
    );
    fs.seed(
        root.join("anycrate/Cargo.toml"),
        b"[package]\nname = \"anycrate\"\nversion = \"0.1.0\"\n".to_vec(),
    );
    fs.seed(
        root.join("anycrate/src/lib.rs"),
        b"pub fn ok() {}\n".to_vec(),
    );
    fs.seed(
        root.join("anycrate/tests/ui/case.rs"),
        b"fn main() {}\n".to_vec(),
    );
    fs.seed(
        root.join("anycrate/tests/ui/case.stderr"),
        b"error\n".to_vec(),
    );
    fs.seed(
        root.join("anycrate/tests/dangling/real_orphan.rs"),
        b"fn unused() {}\n".to_vec(),
    );

    let findings = check_workspace_imports(&fs, root).unwrap();
    assert!(
        !findings
            .iter()
            .any(|f| f.rule == "R8" && f.file.ends_with("tests/ui/case.rs")),
        "trybuild UI fixture with .stderr must be exempt: {findings:?}"
    );
    assert!(
        findings
            .iter()
            .any(|f| f.rule == "R8" && f.file.ends_with("tests/dangling/real_orphan.rs")),
        "unpaired file under tests/ subdir must trigger R8: {findings:?}"
    );
}
