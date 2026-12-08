//! Showcase manifests, frames, converter fallback and cleanup through the asset ports.

use super::*;

fn seed_scout_showcase_fs(with_magick: bool, with_convert: bool) -> MemAssetFs {
    let fs = MemAssetFs::default();
    fs.insert_exe("gdk-pixbuf-thumbnailer", "/usr/bin/gdk-pixbuf-thumbnailer");
    if with_magick {
        fs.insert_exe("magick", "/usr/bin/magick");
    }
    if with_convert {
        fs.insert_exe("convert", "/usr/bin/convert");
    }
    let examples = repo_root().join("src/rust/applications/forge-game-scout/assets/art");
    for name in SCOUT_FILES {
        let bytes = std::fs::read(examples.join(name)).unwrap();
        fs.insert_file(
            format!("/repo/src/rust/applications/forge-game-scout/assets/art/{name}"),
            bytes,
        );
    }
    fs
}

fn showcase_opts(out_dir: &str) -> CharacterShowcaseOptions {
    CharacterShowcaseOptions {
        repo_root: PathBuf::from("/repo"),
        examples_dir: PathBuf::from("/repo/src/rust/applications/forge-game-scout/assets/art"),
        output_dir: PathBuf::from(out_dir),
    }
}

fn wire_service(
    fs: MemAssetFs,
    proc_client: FakeRasterProc,
) -> forge_asset_pipeline::AssetCookService<MemAssetFs, FakeRasterProc> {
    let group = register_asset_cook_with(AssetCookConfig::default(), fs, proc_client).unwrap();
    let frozen = Registry::new().register(group).unwrap().freeze().unwrap();
    let ((), factories) = frozen.into_factories();
    factories.service.create().unwrap()
}

fn showcase(
    svc: &forge_asset_pipeline::AssetCookService<MemAssetFs, FakeRasterProc>,
    opts: &CharacterShowcaseOptions,
) -> Result<CharacterShowcaseReport, CookError> {
    let (fs, process) = svc.ports();
    forge_game_scout::cook::build_character_showcase(fs, process, opts)
}

#[test]
fn showcase_exports_manifest_timing_converter_fallback_and_deletes_scratch() {
    let fs = seed_scout_showcase_fs(false, true);
    let proc_client = FakeRasterProc::new(fs.clone());
    let svc = wire_service(fs.clone(), proc_client.clone());
    let opts = showcase_opts("/out/showcase");

    let report = showcase(&svc, &opts).unwrap();
    assert_eq!(
        report,
        CharacterShowcaseReport {
            clip_count: 16,
            frame_count: 103,
        }
    );
    assert_eq!(proc_client.calls(), 2 + 16 * 4);
    let recorded = proc_client.recorded();
    assert!(recorded
        .iter()
        .filter(|r| !r.program.contains("gdk-pixbuf-thumbnailer"))
        .all(|r| r.program == "/usr/bin/convert"));

    let mannequin = fs.get_file("/out/showcase/mannequin-idle.png").unwrap();
    let pixel = fs.get_file("/out/showcase/pixel-idle.png").unwrap();
    assert_eq!(parse_png_dimensions(&mannequin).unwrap(), (32, 44));
    assert_eq!(parse_png_dimensions(&pixel).unwrap(), (32, 44));
    assert_ne!(mannequin, pixel);

    for view in ["idle", "front", "back", "ladder"] {
        let src =
            format!("/repo/src/rust/applications/forge-game-scout/assets/art/room-one-scout-illustrated-{view}.svg");
        let dst = format!("/out/showcase/scout-illustrated-{view}.svg");
        assert_eq!(fs.get_file(&dst).unwrap(), fs.get_file(&src).unwrap());
    }
    let sheet = fs.get_file("/out/showcase/illustrated-sheet.png").unwrap();
    assert_eq!(
        parse_png_dimensions(&sheet).unwrap(),
        (32 * 8 * 4, 44 * 13 * 4)
    );
    let atlas_manifest: Value = serde_json::from_slice(
        &fs.get_file("/out/showcase/illustrated-manifest.json")
            .unwrap(),
    )
    .unwrap();
    assert_eq!(atlas_manifest["image"], "illustrated-sheet.png");
    assert_eq!(atlas_manifest["version"], 2);
    assert_eq!(atlas_manifest["atlas_scale"], 4);

    let recipe_bytes = fs
        .get_file("/repo/src/rust/applications/forge-game-scout/assets/art/room-one-scout.json")
        .unwrap();
    let recipe = parse_recipe_json(std::str::from_utf8(&recipe_bytes).unwrap()).unwrap();
    let manifest: Value =
        serde_json::from_slice(&fs.get_file("/out/showcase/showcase-manifest.json").unwrap())
            .unwrap();
    assert_eq!(manifest["schema_version"], 1);
    assert_eq!(manifest["clip_count"], 16);
    assert_eq!(manifest["frame_count"], 103);
    assert_eq!(manifest["gif_preview"]["background"], "#121721");
    for name in SCOUT_FILES {
        let rel = format!("src/rust/applications/forge-game-scout/assets/art/{name}");
        let raw = fs.get_file(format!("/repo/{rel}")).unwrap();
        assert_eq!(manifest["sources"][&rel], sha256_hex(&raw));
    }

    let clips = manifest["clips"].as_array().unwrap();
    assert_eq!(clips.len(), 16);
    for (entry, (clip_name, frames)) in clips.iter().zip(recipe.clips.iter()) {
        assert_eq!(entry["id"], clip_name.as_str());
        assert_eq!(entry["frame_count"], frames.len());
        let expected_delays = gif_delays(frames).unwrap();
        let expected_ms: i32 = frames.iter().map(|f| f.duration_ms).sum();
        assert_eq!(entry["duration_ms"], expected_ms);
        assert_eq!(
            entry["gif_delays_centiseconds"],
            serde_json::json!(expected_delays)
        );
        let png = fs
            .get_file(format!("/out/showcase/clips/{clip_name}.png"))
            .unwrap();
        assert_eq!(
            parse_png_dimensions(&png).unwrap(),
            (32 * frames.len() as u32 * 4, 44 * 4)
        );
        let gif = fs
            .get_file(format!("/out/showcase/clips/{clip_name}.gif"))
            .unwrap();
        assert!(gif.starts_with(b"GIF89a"));
    }
    assert_eq!(clips[1]["id"], "walk");
    assert_eq!(
        clips[1]["gif_delays_centiseconds"],
        serde_json::json!([11, 8, 11, 8])
    );
    let walk_gif_req = recorded
        .iter()
        .find(|r| r.args.last().is_some_and(|a| a.ends_with("clips/walk.gif")))
        .unwrap();
    assert!(walk_gif_req.args.windows(2).any(|w| w == ["-delay", "11"]));
    assert!(walk_gif_req
        .args
        .windows(2)
        .any(|w| w == ["-background", "#121721"]));
    assert!(!fs.has_scratch_prefix(Path::new("/out/showcase"), ".scout-showcase-"));
    assert!(fs.removed_dirs().iter().any(|path| {
        path.parent() == Some(Path::new("/out/showcase"))
            && path
                .file_name()
                .is_some_and(|name| name.to_string_lossy().starts_with(".scout-showcase-"))
    }));

    // Existing `magick` takes precedence over `convert` when both are installed.
    let fs_magick = seed_scout_showcase_fs(true, true);
    let proc_magick = FakeRasterProc::new(fs_magick.clone());
    let svc_magick = wire_service(fs_magick.clone(), proc_magick.clone());
    let magick_report = showcase(&svc_magick, &showcase_opts("/out/showcase-magick")).unwrap();
    assert_eq!(magick_report, report);
    assert!(proc_magick
        .recorded()
        .iter()
        .filter(|r| !r.program.contains("gdk-pixbuf-thumbnailer"))
        .all(|r| r.program == "/usr/bin/magick"));
    assert!(!fs_magick.has_scratch_prefix(Path::new("/out/showcase-magick"), ".scout-showcase-"));
}

#[test]
fn showcase_handles_process_failures_halts_missing_converter_and_invalid_recipes() {
    // 1. Crop non-zero exit (call 4 = first clip `idle` crop).
    let fs_crop = seed_scout_showcase_fs(false, true);
    let proc_crop = FakeRasterProc::with_script(
        fs_crop.clone(),
        ProcScript::ExitError {
            call_index: 4,
            code: 1,
            stderr: "crop boom\n".into(),
        },
    );
    let err = showcase(
        &wire_service(fs_crop.clone(), proc_crop),
        &showcase_opts("/out/fail-crop"),
    )
    .unwrap_err();
    assert_eq!(
        err,
        CookError::Process("ImageMagick crop failed for idle: crop boom".into())
    );
    assert!(fs_crop
        .get_file("/out/fail-crop/showcase-manifest.json")
        .is_none());
    assert!(!fs_crop.has_scratch_prefix(Path::new("/out/fail-crop"), ".scout-showcase-"));

    // 2. GIF export non-zero exit (call 5 = first clip `idle` GIF).
    let fs_gif = seed_scout_showcase_fs(false, true);
    let proc_gif = FakeRasterProc::with_script(
        fs_gif.clone(),
        ProcScript::ExitError {
            call_index: 5,
            code: 2,
            stderr: "gif boom".into(),
        },
    );
    let err = showcase(
        &wire_service(fs_gif.clone(), proc_gif),
        &showcase_opts("/out/fail-gif"),
    )
    .unwrap_err();
    assert_eq!(
        err,
        CookError::Process("ImageMagick GIF export failed for idle: gif boom".into())
    );
    assert!(fs_gif
        .get_file("/out/fail-gif/showcase-manifest.json")
        .is_none());
    assert!(!fs_gif.has_scratch_prefix(Path::new("/out/fail-gif"), ".scout-showcase-"));

    // 3. Unexpected halt mid-pipeline (call 6 = `walk` ribbon thumbnailer).
    let fs_halt = seed_scout_showcase_fs(false, true);
    let proc_halt = FakeRasterProc::with_script(
        fs_halt.clone(),
        ProcScript::Halt {
            call_index: 6,
            message: "raster worker halted".into(),
        },
    );
    let err = showcase(
        &wire_service(fs_halt.clone(), proc_halt),
        &showcase_opts("/out/fail-halt"),
    )
    .unwrap_err();
    assert_eq!(err, CookError::Process("raster worker halted".into()));
    assert!(fs_halt
        .get_file("/out/fail-halt/showcase-manifest.json")
        .is_none());
    assert!(!fs_halt.has_scratch_prefix(Path::new("/out/fail-halt"), ".scout-showcase-"));

    // 4. Converter disappears after atlas export -> explicit ImageMagick requirement error.
    let fs_no_im = seed_scout_showcase_fs(false, true);
    fs_no_im.limit_exe_resolves("convert", 1);
    let err = showcase(
        &wire_service(fs_no_im.clone(), FakeRasterProc::new(fs_no_im.clone())),
        &showcase_opts("/out/fail-im"),
    )
    .unwrap_err();
    assert_eq!(
        err,
        CookError::Process(
            "Existing ImageMagick is required; this exporter installs nothing".into()
        )
    );
    assert!(!fs_no_im.has_scratch_prefix(Path::new("/out/fail-im"), ".scout-showcase-"));

    // 5. Recipe UTF-8, clip/frame count, and showcase manifest pivot rejections.
    let fs_bad = seed_scout_showcase_fs(false, true);
    let recipe_path = "/repo/src/rust/applications/forge-game-scout/assets/art/room-one-scout.json";
    let orig_recipe = fs_bad.get_file(recipe_path).unwrap();
    fs_bad.insert_file(recipe_path, vec![0xff, 0xfe]);
    let svc_bad = wire_service(fs_bad.clone(), FakeRasterProc::new(fs_bad.clone()));
    assert_eq!(
        showcase(&svc_bad, &showcase_opts("/out/bad-utf8")).unwrap_err(),
        CookError::Recipe("Scout recipe invalid UTF-8".into())
    );

    let mut short_val: Value = serde_json::from_slice(&orig_recipe).unwrap();
    short_val["clips"]
        .as_object_mut()
        .unwrap()
        .remove("barrel_jump_off");
    fs_bad.insert_file(recipe_path, serde_json::to_vec(&short_val).unwrap());
    assert_eq!(
        showcase(&svc_bad, &showcase_opts("/out/bad-count")).unwrap_err(),
        CookError::Recipe("expected 16 Scout clips / 103 frames, found 15 / 93".into())
    );

    let mut bad_pivot: Value = serde_json::from_slice(&orig_recipe).unwrap();
    bad_pivot["canvas"]["pivot"] = serde_json::json!([12, 41]);
    fs_bad.insert_file(recipe_path, serde_json::to_vec(&bad_pivot).unwrap());
    assert_eq!(
        showcase(&svc_bad, &showcase_opts("/out/bad-pivot")).unwrap_err(),
        CookError::Recipe("Scout illustrated manifest metadata mismatch".into())
    );
    assert!(!fs_bad.has_scratch_prefix(Path::new("/out/bad-pivot"), ".scout-showcase-"));
}
