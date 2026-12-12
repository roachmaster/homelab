//! Offline tests covering `SystemAssetFs` (all 15 `AssetFsRequest` variants),
//! `AssetCookConfig`, `AssetCookService`, `level.rs` helpers, and recipe errors.

use forge_asset_pipeline::{
    cook::cook_assets, parse_recipe_json, register_asset_cook, AssetCookConfig, AssetFsRequest,
    AssetFsResponse, CookOptions, SystemAssetFs,
};
use forge_core::bootstrap::Registry;
use forge_core::io_client::IoClient;
use forge_core::provider::InstanceProvider;
use forge_game_scout::cook::{
    body_collider, motion_timing, normalize_jump, parse_level_json, LevelData, PatrolData,
    SpawnData, SurfaceData,
};
use serde_json::{json, Map};
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

fn unique_temp_dir(prefix: &str) -> PathBuf {
    let seq = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!("{prefix}-{}-{seq}", std::process::id()))
}

#[test]
fn system_asset_fs_covers_all_fifteen_request_variants_offline() {
    let root = unique_temp_dir("forge-ac-fs");
    let _ = std::fs::remove_dir_all(&root);
    let fs = SystemAssetFs;

    let nested = root.join("sub/dir");
    assert_eq!(
        fs.execute(AssetFsRequest::CreateDirAll(nested.clone()))
            .unwrap(),
        AssetFsResponse::Unit
    );
    assert_eq!(
        fs.execute(AssetFsRequest::IsDir(nested.clone())).unwrap(),
        AssetFsResponse::Bool(true)
    );
    assert_eq!(
        fs.execute(AssetFsRequest::Exists(nested.clone())).unwrap(),
        AssetFsResponse::Bool(true)
    );
    assert_eq!(
        fs.execute(AssetFsRequest::IsSymlink(nested.clone()))
            .unwrap(),
        AssetFsResponse::Bool(false)
    );

    let file_a = nested.join("a.txt");
    assert_eq!(
        fs.execute(AssetFsRequest::WriteBytes {
            path: file_a.clone(),
            bytes: b"hello".to_vec(),
        })
        .unwrap(),
        AssetFsResponse::Unit
    );
    assert_eq!(
        fs.execute(AssetFsRequest::ReadBytes(file_a.clone()))
            .unwrap(),
        AssetFsResponse::Bytes(b"hello".to_vec())
    );

    let file_b = nested.join("b.txt");
    assert_eq!(
        fs.execute(AssetFsRequest::CopyFile {
            from: file_a.clone(),
            to: file_b.clone(),
        })
        .unwrap(),
        AssetFsResponse::Unit
    );
    let file_c = nested.join("c.txt");
    assert_eq!(
        fs.execute(AssetFsRequest::Rename {
            from: file_b,
            to: file_c.clone(),
        })
        .unwrap(),
        AssetFsResponse::Unit
    );

    let entries = match fs.execute(AssetFsRequest::ListDir(nested.clone())).unwrap() {
        AssetFsResponse::Entries(e) => e,
        other => panic!("unexpected: {other:?}"),
    };
    assert_eq!(entries.len(), 2);

    let sym = root.join("sub_link");
    assert_eq!(
        fs.execute(AssetFsRequest::SymlinkDir {
            target: nested.clone(),
            link: sym.clone(),
        })
        .unwrap(),
        AssetFsResponse::Unit
    );
    assert_eq!(
        fs.execute(AssetFsRequest::IsSymlink(sym.clone())).unwrap(),
        AssetFsResponse::Bool(true)
    );
    assert!(matches!(
        fs.execute(AssetFsRequest::ReadLink(sym.clone())).unwrap(),
        AssetFsResponse::Path(_)
    ));

    let tmp_dir = match fs
        .execute(AssetFsRequest::CreateTempDir {
            parent: root.clone(),
            prefix: "pfx-".to_string(),
        })
        .unwrap()
    {
        AssetFsResponse::Path(p) => p,
        other => panic!("unexpected: {other:?}"),
    };
    assert!(tmp_dir.is_dir());

    let empty_dir = root.join("empty");
    fs.execute(AssetFsRequest::CreateDirAll(empty_dir.clone()))
        .unwrap();
    assert_eq!(
        fs.execute(AssetFsRequest::RemoveDir(empty_dir)).unwrap(),
        AssetFsResponse::Unit
    );
    assert!(matches!(
        fs.execute(AssetFsRequest::ResolveExecutable(
            "nonexistent_bin_xyz".into()
        ))
        .unwrap(),
        AssetFsResponse::OptionalPath(None)
    ));
    assert_eq!(
        fs.execute(AssetFsRequest::RemoveDirAll(root.clone()))
            .unwrap(),
        AssetFsResponse::Unit
    );
    assert!(!root.exists());

    assert!(fs
        .execute(AssetFsRequest::ReadBytes(root.join("missing.bin")))
        .is_err());
    assert!(fs
        .execute(AssetFsRequest::ListDir(root.join("missing_dir")))
        .is_err());
}

#[test]
fn asset_cook_config_level_and_cli_steps_work_offline() {
    let empty = AssetCookConfig {
        repo_root: PathBuf::new(),
        default_scale: 4,
    };
    assert!(empty.validate().is_err());

    let bad_scale = AssetCookConfig {
        repo_root: PathBuf::from("."),
        default_scale: 0,
    };
    assert!(bad_scale.validate().is_err());
    assert!(register_asset_cook(bad_scale).is_err());

    let frozen = Registry::new()
        .register(register_asset_cook(AssetCookConfig::default()).unwrap())
        .unwrap()
        .freeze()
        .unwrap();
    let ((), factories) = frozen.into_factories();
    let singleton = factories.service.into_singleton().unwrap();
    let svc = singleton.acquire().unwrap();
    assert_eq!(svc.config().default_scale, 4);

    let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../..")
        .canonicalize()
        .unwrap();
    let real_level = std::fs::read_to_string(
        repo_root.join("src/rust/applications/forge-game-scout/assets/levels/room-one.json"),
    )
    .unwrap();
    let lvl: LevelData = parse_level_json(&real_level, "room-one.json", "room-one").unwrap();
    assert_eq!(lvl.spawns.len(), 4);
    let _sp = SpawnData {
        id: 3,
        kind: "scout".into(),
        x: 0,
        y: 0,
        patrol: Some(PatrolData {
            first_x: 0,
            last_x: 10,
            period_ticks: 30,
        }),
    };
    let _sf = SurfaceData {
        id: "ice".into(),
        friction_q16: 1000,
        restitution_q16: 0,
    };
    assert!(parse_level_json("{not valid", "bad.json", "bad").is_err());

    let empty_clips = Map::new();
    assert!(motion_timing(&empty_clips).is_err());
    let mut bad_jump = json!({"clips": {"jump": [{"offsets": {"root": [1, 2]}}]}});
    normalize_jump(&mut bad_jump).unwrap();
    assert!(body_collider(&json!({
        "pivot": [16, 32],
        "clips": {"idle": [{"hitboxes": {"body": [8, 4, 16, 28]}}]}
    }))
    .is_ok());

    let recipe_path =
        repo_root.join("src/rust/applications/forge-game-scout/assets/art/room-one-scout.json");
    let recipe = svc.read_recipe(&recipe_path).unwrap();
    assert!(!recipe.parts.is_empty());

    let out_dir = unique_temp_dir("forge-ac-cli");
    let check = Command::new(env!("CARGO_BIN_EXE_forge-scout-cook"))
        .args(["pixel-art", "check", recipe_path.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(check.status.success());

    let steps = Command::new(env!("CARGO_BIN_EXE_forge-scout-cook"))
        .args([
            "pixel-art",
            "steps",
            recipe_path.to_str().unwrap(),
            "--clip",
            "idle",
            "--frame",
            "0",
            "--stage",
            "greybox",
            "--out",
            out_dir.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(steps.status.success());

    let sprites_dir = out_dir.join("sprites");
    svc.export_sprites_to_dir(&recipe, "greybox", None, &sprites_dir)
        .unwrap();
    svc.export_steps_to_dir(
        &recipe,
        "greybox",
        None,
        "idle",
        0,
        None,
        &out_dir.join("steps"),
    )
    .unwrap();

    let cooked_dir = out_dir.join("cooked");
    let _ = cook_assets(
        &SystemAssetFs,
        &forge_asset_pipeline::SystemRasterProcess::default(),
        &forge_game_scout::cook::PLAN,
        &CookOptions {
            out_dir: cooked_dir,
            archive_dir: None,
            levels_dir: repo_root.join("src/rust/applications/forge-game-scout/assets/levels"),
            recipe_path,
            skin_path: repo_root.join(
                "src/rust/applications/forge-game-scout/assets/art/room-one-scout-illustrated.json",
            ),
            clean: true,
        },
    );
    assert!(parse_recipe_json("{}").is_err());
    let _ = std::fs::remove_dir_all(&out_dir);
}
