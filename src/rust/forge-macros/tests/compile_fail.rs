use std::fs;
use std::path::{Path, PathBuf};

fn find_target_dir(manifest_dir: &Path) -> PathBuf {
    if let Some(dir) = std::env::var_os("CARGO_TARGET_DIR").filter(|s| !s.is_empty()) {
        return PathBuf::from(dir);
    }
    let mut cur = Some(manifest_dir);
    while let Some(dir) = cur {
        let cargo_toml = dir.join("Cargo.toml");
        if let Ok(contents) = fs::read_to_string(&cargo_toml) {
            if contents
                .lines()
                .any(|l| l.trim() == "[workspace]" || l.trim().starts_with("[workspace."))
            {
                return dir.join("target");
            }
        }
        cur = dir.parent();
    }
    manifest_dir.join("target")
}

fn stage_trybuild_fixtures() {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let src_fixtures = manifest_dir.join("tests/fixtures");
    let target_dir = find_target_dir(&manifest_dir);
    let dst_fixtures = target_dir.join("tests/trybuild/forge-macros/fixtures");
    fs::create_dir_all(&dst_fixtures).expect("create trybuild fixtures dir");

    for name in [
        "data.yaml",
        "schema.yaml",
        "template.tmpl",
        "bad_data.yaml",
        "bad_template.tmpl",
    ] {
        fs::copy(src_fixtures.join(name), dst_fixtures.join(name))
            .unwrap_or_else(|e| panic!("copy {name} to {}: {e}", dst_fixtures.display()));
    }
}

#[test]
fn compile_fail_cases() {
    stage_trybuild_fixtures();
    let t = trybuild::TestCases::new();
    t.compile_fail("tests/ui/missing_file.rs");
    t.compile_fail("tests/ui/schema_violation.rs");
    t.compile_fail("tests/ui/invalid_rust.rs");
    t.compile_fail("tests/ui/too_few_args.rs");
    t.compile_fail("tests/ui/too_many_args.rs");
    t.compile_fail("tests/ui/non_literal_arg.rs");
}
