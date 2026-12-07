//! Unit tests verifying the split between `build_ui_assets` and `cook_game_assets`.

use super::*;
use crate::boot::memory::{MemoryRepoFs, MemoryRepoProcess};

#[test]
fn build_ui_assets_builds_wasm_and_ui_without_invoking_forge_asset_cook() {
    let fs = MemoryRepoFs::new();
    let proc = MemoryRepoProcess::default();
    let rust_root = Path::new("/repo/src/rust");

    let (output, _wasm) = build_ui_assets(&fs, &proc, rust_root).unwrap();
    assert_eq!(output, rust_root.join("target/ui-assets/build-/assets"));

    let calls = proc.recorded_requests();
    assert_eq!(calls.len(), 2);
    assert!(calls[0].args.iter().any(|a| a == "forge-ide-web"));
    assert!(calls[0].args.iter().any(|a| a == "wasm32-unknown-unknown"));
    assert!(calls[1].args.iter().any(|a| a == "forge-ui-assets"));
    assert!(
        !calls
            .iter()
            .any(|req| req.args.iter().any(|a| a == "forge-asset-cook")),
        "ui-build must not invoke forge-asset-cook: {calls:?}"
    );

    let fs_calls = fs.recorded_requests();
    assert!(
        !fs_calls
            .iter()
            .any(|req| matches!(req, RepoFsRequest::CopyTreeFollowRoot { .. })),
        "ui-build must not copy cooked game assets: {fs_calls:?}"
    );
}

#[test]
fn cook_game_assets_runs_forge_asset_cook_separately_with_optional_out_and_archive() {
    let fs = MemoryRepoFs::new();
    let proc = MemoryRepoProcess::default();
    let rust_root = Path::new("/repo/src/rust");

    let default_dest = cook_game_assets(&fs, &proc, rust_root, None, None).unwrap();
    assert_eq!(
        default_dest,
        rust_root.join("target/game-assets/cook-/game-assets")
    );

    let custom_out = Path::new("/tmp/custom-game-assets");
    let custom_dest = cook_game_assets(
        &fs,
        &proc,
        rust_root,
        Some(custom_out),
        Some("/tmp/replay.tar"),
    )
    .unwrap();
    assert_eq!(custom_dest, custom_out);

    let calls = proc.recorded_requests();
    assert_eq!(calls.len(), 2);
    for call in &calls {
        assert!(call.args.iter().any(|a| a == "forge-asset-cook"));
        assert!(!call.args.iter().any(|a| a == "forge-ide-web"));
        assert!(!call.args.iter().any(|a| a == "forge-ui-assets"));
    }
    assert!(!calls[0].args.iter().any(|a| a == "--archive"));
    assert!(calls[1]
        .args
        .windows(2)
        .any(|w| w == ["--archive", "/tmp/replay.tar"]));

    let fs_calls = fs.recorded_requests();
    assert!(fs_calls.iter().any(|req| matches!(
        req,
        RepoFsRequest::CopyTreeFollowRoot { to, skip_names, .. }
            if to == custom_out && skip_names == &vec!["cook-state.json".to_string()]
    )));
}
