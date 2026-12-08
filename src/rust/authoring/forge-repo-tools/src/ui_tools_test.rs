//! Unit tests verifying UI asset builds, checks, game cooking, and release-assets composition.

use super::*;
use crate::boot::memory::{MemoryRepoFs, MemoryRepoProcess};

#[test]
fn build_ui_assets_builds_wasm_and_ui_without_invoking_scout_cook() {
    let fs = MemoryRepoFs::new();
    let proc = MemoryRepoProcess::default();
    let rust_root = Path::new("/repo/src/rust");

    let (output, _wasm) = build_ui_assets(&fs, &proc, rust_root).unwrap();
    assert_eq!(output, rust_root.join("target/ui-assets/build-/assets"));

    let calls = proc.recorded_requests();
    assert_eq!(calls.len(), 2);
    assert!(calls[0].args.iter().any(|a| a == "forge-portal-web"));
    assert!(calls[0].args.iter().any(|a| a == "wasm32-unknown-unknown"));
    assert!(calls[1].args.iter().any(|a| a == "forge-ui-assets"));
    assert!(
        !calls
            .iter()
            .any(|req| req.args.iter().any(|a| a == "forge-scout-cook")),
        "ui-build must not invoke forge-scout-cook: {calls:?}"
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
fn cook_game_assets_runs_scout_cook_separately_with_optional_out_and_archive() {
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
        assert!(call.args.iter().any(|a| a == "forge-scout-cook"));
        assert!(!call.args.iter().any(|a| a == "forge-portal-web"));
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

#[test]
fn check_ui_assets_verifies_ui_builds_without_invoking_scout_cook() {
    let fs = MemoryRepoFs::new();
    let proc = MemoryRepoProcess::default();
    let rust_root = Path::new("/repo/src/rust");
    let expected_assets = rust_root.join("target/ui-assets/build-/assets");
    fs.seed(
        expected_assets.join("index.html"),
        b"<!doctype html>".to_vec(),
    );
    fs.seed(expected_assets.join("main.js"), b"export {};".to_vec());
    fs.seed(expected_assets.join("worker.js"), b"export {};".to_vec());

    let assets = check_ui_assets(&fs, &proc, rust_root).unwrap();
    assert_eq!(assets, expected_assets);

    let calls = proc.recorded_requests();
    assert_eq!(calls.len(), 11);
    assert_eq!(calls.iter().filter(|req| req.program == "cargo").count(), 4);
    assert_eq!(calls.iter().filter(|req| req.program == "node").count(), 7);
    assert!(
        !calls
            .iter()
            .any(|req| req.args.iter().any(|a| a == "forge-scout-cook")),
        "ui-check must not invoke forge-scout-cook: {calls:?}"
    );

    let fs_calls = fs.recorded_requests();
    assert!(
        !fs_calls
            .iter()
            .any(|req| matches!(req, RepoFsRequest::CopyTreeFollowRoot { .. })),
        "ui-check must not copy cooked game assets: {fs_calls:?}"
    );
}

#[test]
fn build_release_assets_composes_ui_check_and_game_cook_into_assets_game_assets() {
    let rust_root = Path::new("/repo/src/rust");
    let expected_assets = rust_root.join("target/ui-assets/build-/assets");
    let expected_tmp = rust_root.join("target/tmp");
    let expected_cooked = expected_tmp.join("cook-/cooked-game");
    let expected_cooked_str = expected_cooked.to_string_lossy().into_owned();
    let expected_game_assets = expected_assets.join("game-assets");

    for archive in [None, Some("/tmp/replay.tar")] {
        let fs = MemoryRepoFs::new();
        let proc = MemoryRepoProcess::default();
        fs.seed(
            expected_assets.join("index.html"),
            b"<!doctype html>".to_vec(),
        );
        fs.seed(expected_assets.join("main.js"), b"export {};".to_vec());
        fs.seed(expected_assets.join("worker.js"), b"export {};".to_vec());

        let assets = build_release_assets(&fs, &proc, rust_root, archive).unwrap();
        assert_eq!(assets, expected_assets);

        let calls = proc.recorded_requests();
        assert_eq!(calls.len(), 12);
        assert!(
            !calls[..11]
                .iter()
                .any(|req| req.args.iter().any(|a| a == "forge-scout-cook")),
            "ui-check portion of release-assets must not invoke forge-scout-cook: {:?}",
            &calls[..11]
        );

        let cook_call = &calls[11];
        assert_eq!(cook_call.program, "cargo");
        assert!(cook_call.args.iter().any(|a| a == "forge-scout-cook"));
        let has_out = cook_call
            .args
            .windows(2)
            .any(|w| w == ["--out", expected_cooked_str.as_str()]);
        assert!(has_out);
        match archive {
            Some(path) => {
                let has_archive = cook_call.args.windows(2).any(|w| w == ["--archive", path]);
                assert!(has_archive);
            }
            None => assert!(!cook_call.args.iter().any(|a| a == "--archive")),
        }

        let fs_calls = fs.recorded_requests();
        assert!(fs_calls.iter().any(|req| matches!(
            req,
            RepoFsRequest::CreateTempDir { parent, prefix }
                if parent.as_path() == expected_tmp.as_path() && prefix == "cook-"
        )));
        assert!(fs_calls.iter().any(|req| matches!(
            req,
            RepoFsRequest::CopyTreeFollowRoot {
                from,
                to,
                skip_names
            } if from.as_path() == expected_cooked.as_path()
                && to.as_path() == expected_game_assets.as_path()
                && skip_names == &vec!["cook-state.json".to_string()]
        )));
    }
}

#[test]
fn protected_prebuilt_assets_require_all_three_reproducible_modules_before_running_native_tools() {
    let fs = MemoryRepoFs::new();
    let proc = MemoryRepoProcess::default();
    let root = Path::new("/repo/src/rust");
    let target = Path::new("/protected/target");
    let first = target.join("release-wasm-a/wasm32-unknown-unknown/release");
    let second = target.join("release-wasm-b/wasm32-unknown-unknown/release");
    for wasm in [
        "forge_portal_web.wasm",
        "forge_game_scout.wasm",
        "examples/studio_worker.wasm",
    ] {
        fs.seed(first.join(wasm), b"wasm");
        fs.seed(second.join(wasm), b"wasm");
    }
    fs.seed(second.join("examples/studio_worker.wasm"), b"other");
    assert!(release_assets_prebuilt(&fs, &proc, root, target, None)
        .unwrap_err()
        .to_string()
        .contains("examples/studio_worker.wasm"));
    assert_eq!(proc.call_count(), 0);
    fs.seed(second.join("examples/studio_worker.wasm"), b"wasm");
    release_assets_prebuilt(&fs, &proc, root, target, None).unwrap();
    let calls = proc.recorded_requests();
    assert_eq!(calls.len(), 10);
    for (call, dir) in calls[..2].iter().zip([first, second]) {
        assert_eq!(call.program, "/protected/target/debug/forge-ui-assets");
        assert!(call.args.contains(
            &dir.join("examples/studio_worker.wasm")
                .display()
                .to_string()
        ));
        assert!(call
            .args
            .contains(&dir.join("forge_portal_web.wasm").display().to_string()));
        assert!(call
            .args
            .contains(&dir.join("forge_game_scout.wasm").display().to_string()));
    }
    assert!(calls[2..9].iter().all(|call| call.program == "node"));
    assert_eq!(calls[9].program, "/protected/target/debug/forge-scout-cook");
}
