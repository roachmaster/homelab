use std::path::Path;
use std::process::Command;

fn cook_bin() -> Command {
    Command::new(env!("CARGO_BIN_EXE_forge-scout-cook"))
}

#[test]
fn forge_asset_cook_cli_help_check_and_error_paths() {
    let help = cook_bin().arg("--help").output().unwrap();
    assert!(help.status.success());
    assert!(String::from_utf8_lossy(&help.stdout).contains("Usage:"));

    assert!(!cook_bin().arg("unknown").output().unwrap().status.success());
    assert!(!cook_bin()
        .arg("pixel-art")
        .output()
        .unwrap()
        .status
        .success());
    assert!(!cook_bin()
        .args(["pixel-art", "check"])
        .output()
        .unwrap()
        .status
        .success());
    assert!(!cook_bin()
        .args(["pixel-art", "export", "r.json"])
        .output()
        .unwrap()
        .status
        .success());
    assert!(!cook_bin()
        .args(["pixel-art", "export", "r.json", "--stage", "bad"])
        .output()
        .unwrap()
        .status
        .success());
    assert!(!cook_bin()
        .args(["pixel-art", "export", "r.json", "--scale", "abc"])
        .output()
        .unwrap()
        .status
        .success());
    assert!(!cook_bin()
        .args(["pixel-art", "steps", "r.json"])
        .output()
        .unwrap()
        .status
        .success());
    assert!(!cook_bin().arg("cook").output().unwrap().status.success());

    let repo_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../..");
    let sample_recipe = repo_root.join("assets/characters/mannequin.recipe.json");
    if sample_recipe.exists() {
        let out = cook_bin()
            .args(["pixel-art", "check", sample_recipe.to_str().unwrap()])
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
}
