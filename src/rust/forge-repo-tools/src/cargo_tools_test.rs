use super::*;
use crate::boot::memory::{MemoryRepoFs, MemoryRepoProcess};

#[test]
pub(crate) fn shell_word_splitter_preserves_quotes_and_rejects_unterminated() {
    assert_eq!(
        split_shell_words("--config \"my file.toml\" 'a b' c\\ d \"a\\$b\\\\c\\\nd\" \\\"ok")
            .unwrap(),
        vec!["--config", "my file.toml", "a b", "c d", "a$b\\cd", "\"ok"]
    );
    assert!(split_shell_words(r#"--config "unclosed"#).is_err());
    assert!(split_shell_words("--config 'unclosed").is_err());
    assert!(split_shell_words("trailing\\").is_err());
}

#[test]
pub(crate) fn feature_args_validates_exclusivity_and_formats_flags() {
    assert!(feature_args(true, true, "").is_err());
    assert!(feature_args(true, false, "cli").is_err());
    assert_eq!(
        feature_args(true, false, "").unwrap(),
        vec!["--all-features"]
    );
    assert_eq!(
        feature_args(false, true, "cli,yaml").unwrap(),
        vec!["--no-default-features", "--features", "cli,yaml"]
    );
}

#[test]
pub(crate) fn run_cargo_helper_exercises_all_modes_over_doubles() {
    let fs = MemoryRepoFs::new();
    let proc = MemoryRepoProcess::default();
    let root = Path::new("/repo/src/rust");

    for (mode, diag_stderr) in [
        ("run", false),
        ("session", false),
        ("template", true),
        ("ide", true),
        ("agent", true),
        ("remote", true),
    ] {
        proc.push_response(0, b"", b"");
        let opts = CargoHelperOptions {
            args_raw: "--version".into(),
            ..CargoHelperOptions::default()
        };
        let out = run_cargo_helper(&fs, &proc, root, mode, &opts).unwrap();
        assert_eq!(out.exit_code, 0);
        if diag_stderr {
            assert_eq!(out.stderr_lines.len(), 1);
        } else {
            assert_eq!(out.stdout_lines.len(), 1);
        }
    }

    assert!(run_cargo_helper(&fs, &proc, root, "unknown", &CargoHelperOptions::default()).is_err());
}

#[test]
pub(crate) fn run_cargo_helper_asm_validates_metadata_and_outputs() {
    let fs = MemoryRepoFs::new();
    let proc = MemoryRepoProcess::default();
    let root = Path::new("/repo/src/rust");
    let meta = r#"{"packages":[{"name":"forge-clients","targets":[{"name":"forge_clients","kind":["lib"]},{"name":"helper","kind":["bin"]}]}]}"#;

    // Unknown package
    proc.push_response(0, meta.as_bytes(), b"");
    let bad_pkg = CargoHelperOptions {
        package: "missing".into(),
        ..CargoHelperOptions::default()
    };
    assert!(run_cargo_helper(&fs, &proc, root, "asm", &bad_pkg).is_err());

    // Invalid ASM_TARGET
    proc.push_response(0, meta.as_bytes(), b"");
    let bad_tgt = CargoHelperOptions {
        package: "forge-clients".into(),
        asm_target: "invalid".into(),
        ..CargoHelperOptions::default()
    };
    assert!(run_cargo_helper(&fs, &proc, root, "asm", &bad_tgt).is_err());

    // Unique lib target + seeded assembly output
    proc.push_response(0, meta.as_bytes(), b"");
    proc.push_response(0, b"", b"");
    fs.seed(
        "/repo/src/rust/target/asm/forge-clients-forge_clients-/forge_clients.s",
        b"ret\n",
    );
    let ok_opts = CargoHelperOptions {
        package: "forge-clients".into(),
        asm_target: "lib".into(),
        native: true,
        ..CargoHelperOptions::default()
    };
    let out = run_cargo_helper(&fs, &proc, root, "asm", &ok_opts).unwrap();
    assert_eq!(out.exit_code, 0);
    assert!(out.stdout_lines.iter().any(|l| l.starts_with("Assembly: ")));

    // Unique bin target with missing output file returns error
    proc.push_response(0, meta.as_bytes(), b"");
    proc.push_response(0, b"", b"");
    let bin_opts = CargoHelperOptions {
        package: "forge-clients".into(),
        asm_target: "bin:helper".into(),
        ..CargoHelperOptions::default()
    };
    assert!(run_cargo_helper(&fs, &proc, root, "asm", &bin_opts).is_err());
}
