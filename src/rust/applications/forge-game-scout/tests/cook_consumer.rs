//! Independent consumer tests for `forge-scout-cook` over in-memory `IoClient` doubles
//! and real repository Scout/level authoring fixtures.

use forge_asset_pipeline::{
    build_illustrated_sheet_svg, canonical_png, export_sprites, export_steps, parse_png_dimensions,
    parse_recipe_json, register_asset_cook_with, sha256_hex, AssetCookConfig, CookError,
    CookOptions,
};
use forge_core::bootstrap::Registry;
use forge_core::provider::{Factory, InstanceProvider};
use forge_game_scout::cook::{
    gif_delays, parse_level_json, CharacterShowcaseOptions, CharacterShowcaseReport,
};
use serde_json::Value;
use std::path::{Path, PathBuf};

#[path = "../../../game/forge-asset-pipeline/tests/support/cook_memory.rs"]
mod cook_memory;
use cook_memory::{FakeRasterProc, MemAssetFs, ProcScript};

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(4)
        .unwrap()
        .to_path_buf()
}

#[test]
fn registrar_validates_freezes_and_rejects_duplicates() {
    let fs = MemAssetFs::default();
    let proc_client = FakeRasterProc::new(fs.clone());
    assert!(register_asset_cook_with(
        AssetCookConfig {
            repo_root: PathBuf::from("/r"),
            default_scale: 9
        },
        fs.clone(),
        proc_client.clone()
    )
    .is_err());
    assert_eq!(fs.calls(), 0);

    let g1 = register_asset_cook_with(AssetCookConfig::default(), fs.clone(), proc_client.clone())
        .unwrap();
    let g2 = register_asset_cook_with(AssetCookConfig::default(), fs.clone(), proc_client).unwrap();
    let reg = Registry::new().register(g1).unwrap();
    let dup = reg.register(g2).expect_err("duplicate rejected");
    let frozen = dup.into_parts().0.freeze().unwrap();
    let ((), f) = frozen.into_factories();
    let s = f.service.clone().into_singleton().unwrap();
    let t = f.service.into_transient();
    let _ = s.acquire().unwrap();
    let _ = t.acquire().unwrap();
}

#[test]
fn real_scout_recipe_levels_and_full_cook_cache_in_memory() {
    let root = repo_root();
    let fs = MemAssetFs::default();
    fs.insert_exe("gdk-pixbuf-thumbnailer", "/usr/bin/gdk-pixbuf-thumbnailer");
    fs.insert_exe("convert", "/usr/bin/convert");

    let scout_json = std::fs::read_to_string(
        root.join("src/rust/applications/forge-game-scout/assets/art/room-one-scout.json"),
    )
    .unwrap();
    let recipe = parse_recipe_json(&scout_json).unwrap();
    assert_eq!(recipe.clips.len(), 16);
    assert_eq!(recipe.total_frames(), 103);

    // Pure pixel sprite & step exports work with zero subprocesses
    let sprites = export_sprites(&recipe, "final", None).unwrap();
    let dims = parse_png_dimensions(&sprites.png).unwrap();
    assert_eq!(dims, (32 * 8, 44 * 13));
    assert_eq!(canonical_png(&sprites.png).unwrap(), sprites.png);

    let steps = export_steps(&recipe, "greybox", None, "jump", 5, None).unwrap();
    assert!(steps.manifest["steps"].as_array().unwrap().len() > 1);
    assert!(gif_delays(recipe.clip("walk").unwrap())
        .unwrap()
        .iter()
        .all(|&d| d >= 1));

    // Seed Scout recipe, illustrated skin + SVGs, and real levels into MemAssetFs
    fs.insert_file("/src/scout.json", scout_json.as_bytes());
    let examples = root.join("src/rust/applications/forge-game-scout/assets/art");
    for name in [
        "room-one-scout-illustrated.json",
        "room-one-scout-illustrated-idle.svg",
        "room-one-scout-illustrated-front.svg",
        "room-one-scout-illustrated-back.svg",
        "room-one-scout-illustrated-ladder.svg",
    ] {
        fs.insert_file(
            format!("/src/{name}"),
            std::fs::read(examples.join(name)).unwrap(),
        );
    }
    let levels_dir = root.join("src/rust/applications/forge-game-scout/assets/levels");
    for name in ["room-one.json", "traversal-yard.json"] {
        let raw = std::fs::read_to_string(levels_dir.join(name)).unwrap();
        let stem = name.strip_suffix(".json").unwrap();
        let lvl = parse_level_json(&raw, name, stem).unwrap();
        assert_eq!(lvl.id, stem);
        fs.insert_file(format!("/levels/{name}"), raw.as_bytes());
    }

    // Illustrated SVG sheet assembly succeeds cleanly
    let svg_out = build_illustrated_sheet_svg(
        &fs,
        &recipe,
        Path::new("/src/room-one-scout-illustrated.json"),
        4,
    )
    .unwrap();
    assert_eq!(svg_out.scaled_size, [32 * 8 * 4, 44 * 13 * 4]);
    assert_eq!(svg_out.working_size, [32 * 8 * 8, 44 * 13 * 8]);

    let proc_client = FakeRasterProc::new(fs.clone());
    let frozen = Registry::new()
        .register(
            register_asset_cook_with(AssetCookConfig::default(), fs.clone(), proc_client.clone())
                .unwrap(),
        )
        .unwrap()
        .freeze()
        .unwrap();
    let ((), factories) = frozen.into_factories();
    let svc = factories.service.create().unwrap();

    let opts = CookOptions {
        out_dir: PathBuf::from("/out/cooked"),
        levels_dir: PathBuf::from("/levels"),
        recipe_path: PathBuf::from("/src/scout.json"),
        skin_path: PathBuf::from("/src/room-one-scout-illustrated.json"),
        archive_dir: Some(PathBuf::from("/archive")),
        clean: false,
    };

    let first = svc.cook(&forge_game_scout::cook::PLAN, &opts).unwrap();
    assert_eq!(first.entry_count, 4);
    assert!(!first.reused_atlas);
    let calls_after_first = proc_client.calls();
    assert_eq!(calls_after_first, 2);

    // Second cook without --clean reuses the cached atlas with ZERO subprocess calls
    let second = svc.cook(&forge_game_scout::cook::PLAN, &opts).unwrap();
    assert!(second.reused_atlas);
    assert_eq!(second.generation_id, first.generation_id);
    assert_eq!(proc_client.calls(), calls_after_first);
}

const SCOUT_FILES: [&str; 6] = [
    "room-one-scout.json",
    "room-one-scout-illustrated.json",
    "room-one-scout-illustrated-idle.svg",
    "room-one-scout-illustrated-front.svg",
    "room-one-scout-illustrated-back.svg",
    "room-one-scout-illustrated-ladder.svg",
];

#[path = "consumer/showcase.rs"]
mod showcase;
