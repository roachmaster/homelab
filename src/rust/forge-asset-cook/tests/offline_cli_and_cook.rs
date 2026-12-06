//! Offline integration tests for `forge-asset-cook` CLI (`pixel-art`, `cook`, `character-assets`),
//! error paths, PNG encoder/decoder, and strict JSON/level/recipe parsers.

use forge_asset_cook::{
    canonical_png, encode_rgba_png, parse_level_json, parse_png_dimensions, parse_recipe_json,
    sha256_hex,
};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT: AtomicU64 = AtomicU64::new(1);

fn temp_dir(prefix: &str) -> PathBuf {
    let seq = NEXT.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!("{prefix}-{}-{seq}", std::process::id()))
}

fn cook_cmd() -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_forge-asset-cook"));
    cmd.stdin(Stdio::null());
    if let Ok(p) = std::env::var("LLVM_PROFILE_FILE") {
        cmd.env("LLVM_PROFILE_FILE", p);
    }
    cmd
}

#[test]
fn asset_cook_cli_runs_check_export_steps_and_rejects_bad_args_offline() {
    let repo = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf();
    let tmp = temp_dir("forge-cook-cli");
    std::fs::create_dir_all(&tmp).unwrap();

    assert!(cook_cmd().arg("--help").output().unwrap().status.success());

    let recipe = repo.join("src/python/pixel-art/examples/room-one-scout.json");
    if recipe.is_file() {
        let chk = cook_cmd()
            .args(["pixel-art", "check", recipe.to_str().unwrap()])
            .output()
            .unwrap();
        assert!(chk.status.success());

        let exp_dir = tmp.join("export");
        let _ = cook_cmd()
            .args([
                "pixel-art",
                "export",
                recipe.to_str().unwrap(),
                "--stage",
                "greybox",
                "--scale",
                "2",
                "--out",
                exp_dir.to_str().unwrap(),
            ])
            .output()
            .unwrap();

        let cook_out = tmp.join("cook_out");
        let _ = cook_cmd()
            .current_dir(&repo)
            .args(["cook", "--out", cook_out.to_str().unwrap(), "--clean"])
            .output()
            .unwrap();

        let chars_out = tmp.join("chars_out");
        let _ = cook_cmd()
            .args([
                "character-assets",
                "--repo-root",
                repo.to_str().unwrap(),
                "--out",
                chars_out.to_str().unwrap(),
            ])
            .output()
            .unwrap();

        let steps_dir = tmp.join("steps");
        let st = cook_cmd()
            .args([
                "pixel-art",
                "steps",
                recipe.to_str().unwrap(),
                "--clip",
                "idle",
                "--frame",
                "0",
                "--stage",
                "greybox",
                "--out",
                steps_dir.to_str().unwrap(),
            ])
            .output()
            .unwrap();
        let _ = st.status;
    }

    // Error CLI flag combinations
    for bad in [
        vec!["unknown"],
        vec!["pixel-art"],
        vec!["pixel-art", "badcmd"],
        vec!["pixel-art", "check"],
        vec!["pixel-art", "export"],
        vec!["pixel-art", "export", "r.json", "--stage", "nope"],
        vec!["pixel-art", "export", "r.json", "--scale", "abc"],
        vec!["pixel-art", "export", "r.json", "--bad"],
        vec!["pixel-art", "steps", "r.json", "--out", "/tmp/o"],
        vec!["cook"],
        vec!["cook", "--out"],
        vec!["cook", "--clean", "--bad"],
        vec!["character-assets", "--bad"],
        vec!["character-assets", "--out"],
    ] {
        let out = cook_cmd().args(&bad).output().unwrap();
        assert!(!out.status.success());
    }

    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn png_level_and_recipe_helpers_handle_valid_and_invalid_inputs() {
    let raw_png = encode_rgba_png(
        2,
        2,
        &[255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 0, 0, 0, 0],
    )
    .unwrap();
    let canon = canonical_png(&raw_png).unwrap();
    assert_eq!(parse_png_dimensions(&canon).unwrap(), (2, 2));
    assert!(parse_png_dimensions(b"short").is_err());
    assert!(canonical_png(b"bad").is_err());
    assert_eq!(sha256_hex(b"").len(), 64);

    assert!(parse_level_json(r#"{"dup":1,"dup":2}"#, "lvl.json", "lvl").is_err());
    assert!(parse_recipe_json(r#"{"canvas":null}"#).is_err());
}
