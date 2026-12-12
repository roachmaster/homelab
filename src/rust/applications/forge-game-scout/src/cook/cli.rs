//! Thin CLI binary for `forge-scout-cook` (`pixel-art`, `cook`, `character-assets`).

use super::{build_character_showcase, CharacterShowcaseOptions, PLAN};
use forge_asset_pipeline::{register_asset_cook, AssetCookConfig, CookOptions, STAGES};
use forge_core::bootstrap::Registry;
use forge_core::provider::InstanceProvider;
use std::path::PathBuf;
use std::process::ExitCode;

fn run() -> Result<(), String> {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() || matches!(args[0].as_str(), "--help" | "-h") {
        println!(
            "Usage:\n  forge-scout-cook pixel-art check <recipe>\n  forge-scout-cook pixel-art export <recipe> --out DIR [--stage STAGE] [--skin SKIN] [--illustrated SKIN_JSON] [--scale N]\n  forge-scout-cook pixel-art steps <recipe> --clip CLIP --out DIR [--frame N] [--stage STAGE] [--skin SKIN] [--layer NAME]\n  forge-scout-cook cook --out DIR [--archive DIR] [--levels DIR] [--recipe FILE] [--skin FILE] [--clean]\n  forge-scout-cook character-assets [--repo-root DIR] [--examples-dir DIR] [--out DIR]"
        );
        return Ok(());
    }

    let frozen = Registry::new()
        .register(register_asset_cook(AssetCookConfig::default()).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?
        .freeze()
        .map_err(|e| e.to_string())?;
    let ((), factories) = frozen.into_factories();
    let singleton = factories
        .service
        .into_singleton()
        .map_err(|e| e.to_string())?;
    let svc = singleton.acquire().map_err(|e| e.to_string())?;

    let sub = args.remove(0);
    match sub.as_str() {
        "pixel-art" => {
            if args.is_empty() {
                return Err("pixel-art requires check | export | steps".into());
            }
            let cmd = args.remove(0);
            match cmd.as_str() {
                "check" => {
                    let recipe_path =
                        PathBuf::from(args.first().ok_or("pixel-art check requires <recipe>")?);
                    let recipe = svc.read_recipe(&recipe_path).map_err(|e| e.to_string())?;
                    println!(
                        "Valid recipe: {} parts, {} clips",
                        recipe.parts.len(),
                        recipe.clips.len()
                    );
                }
                "export" => {
                    let recipe_path =
                        PathBuf::from(args.first().ok_or("pixel-art export requires <recipe>")?);
                    let mut stage: Option<String> = None;
                    let mut skin: Option<String> = None;
                    let mut out: Option<PathBuf> = None;
                    let mut illustrated: Option<PathBuf> = None;
                    let mut scale: Option<u32> = None;
                    let mut i = 1;
                    while i < args.len() {
                        match args[i].as_str() {
                            "--stage" => {
                                let v = args.get(i + 1).ok_or("--stage requires a value")?;
                                if !STAGES.contains(&v.as_str()) {
                                    return Err(format!("invalid stage: {v}"));
                                }
                                stage = Some(v.clone());
                                i += 2;
                            }
                            "--skin" => {
                                skin =
                                    Some(args.get(i + 1).ok_or("--skin requires a value")?.clone());
                                i += 2;
                            }
                            "--out" => {
                                out = Some(PathBuf::from(
                                    args.get(i + 1).ok_or("--out requires a value")?,
                                ));
                                i += 2;
                            }
                            "--illustrated" => {
                                illustrated = Some(PathBuf::from(
                                    args.get(i + 1).ok_or("--illustrated requires a value")?,
                                ));
                                i += 2;
                            }
                            "--scale" => {
                                let raw = args.get(i + 1).ok_or("--scale requires a value")?;
                                scale = Some(
                                    raw.parse::<u32>()
                                        .map_err(|_| format!("invalid --scale: {raw}"))?,
                                );
                                i += 2;
                            }
                            other => return Err(format!("unrecognized argument: {other}")),
                        }
                    }
                    let out_dir = out.ok_or("pixel-art export requires --out DIR")?;
                    let recipe = svc.read_recipe(&recipe_path).map_err(|e| e.to_string())?;
                    if let Some(skin_json) = illustrated {
                        if skin.is_some() || (stage.is_some() && stage.as_deref() != Some("final"))
                        {
                            return Err(
                                "illustrated export takes its finished art from the illustrated skin"
                                    .into(),
                            );
                        }
                        svc.export_illustrated_to_dir(&recipe, &skin_json, scale, &out_dir)
                            .map_err(|e| e.to_string())?;
                    } else {
                        if scale.is_some() {
                            return Err("--scale requires --illustrated".into());
                        }
                        let st = stage.as_deref().unwrap_or("greybox");
                        svc.export_sprites_to_dir(&recipe, st, skin.as_deref(), &out_dir)
                            .map_err(|e| e.to_string())?;
                    }
                    println!("{}", out_dir.display());
                }
                "steps" => {
                    let recipe_path =
                        PathBuf::from(args.first().ok_or("pixel-art steps requires <recipe>")?);
                    let mut stage: Option<String> = None;
                    let mut skin: Option<String> = None;
                    let mut out: Option<PathBuf> = None;
                    let mut clip: Option<String> = None;
                    let mut frame: usize = 0;
                    let mut layer: Option<String> = None;
                    let mut i = 1;
                    while i < args.len() {
                        match args[i].as_str() {
                            "--stage" => {
                                let v = args.get(i + 1).ok_or("--stage requires a value")?;
                                if !STAGES.contains(&v.as_str()) {
                                    return Err(format!("invalid stage: {v}"));
                                }
                                stage = Some(v.clone());
                                i += 2;
                            }
                            "--skin" => {
                                skin =
                                    Some(args.get(i + 1).ok_or("--skin requires a value")?.clone());
                                i += 2;
                            }
                            "--out" => {
                                out = Some(PathBuf::from(
                                    args.get(i + 1).ok_or("--out requires a value")?,
                                ));
                                i += 2;
                            }
                            "--clip" => {
                                clip =
                                    Some(args.get(i + 1).ok_or("--clip requires a value")?.clone());
                                i += 2;
                            }
                            "--frame" => {
                                let raw = args.get(i + 1).ok_or("--frame requires a value")?;
                                frame = raw
                                    .parse::<usize>()
                                    .map_err(|_| format!("invalid --frame: {raw}"))?;
                                i += 2;
                            }
                            "--layer" => {
                                layer = Some(
                                    args.get(i + 1).ok_or("--layer requires a value")?.clone(),
                                );
                                i += 2;
                            }
                            other => return Err(format!("unrecognized argument: {other}")),
                        }
                    }
                    let out_dir = out.ok_or("pixel-art steps requires --out DIR")?;
                    let clip_name = clip.ok_or("pixel-art steps requires --clip CLIP")?;
                    let recipe = svc.read_recipe(&recipe_path).map_err(|e| e.to_string())?;
                    let st = stage.as_deref().unwrap_or("greybox");
                    svc.export_steps_to_dir(
                        &recipe,
                        st,
                        skin.as_deref(),
                        &clip_name,
                        frame,
                        layer.as_deref(),
                        &out_dir,
                    )
                    .map_err(|e| e.to_string())?;
                    println!("{}", out_dir.display());
                }
                other => return Err(format!("unknown pixel-art command: {other}")),
            }
        }
        "cook" => {
            let mut out: Option<PathBuf> = None;
            let mut archive: Option<PathBuf> = None;
            let mut levels = PathBuf::from("src/rust/applications/forge-game-scout/assets/levels");
            let mut recipe = PathBuf::from(
                "src/rust/applications/forge-game-scout/assets/art/room-one-scout.json",
            );
            let mut skin = PathBuf::from(
                "src/rust/applications/forge-game-scout/assets/art/room-one-scout-illustrated.json",
            );
            let mut clean = false;
            let mut i = 0;
            while i < args.len() {
                match args[i].as_str() {
                    "--out" => {
                        out = Some(PathBuf::from(
                            args.get(i + 1).ok_or("--out requires a value")?,
                        ));
                        i += 2;
                    }
                    "--archive" => {
                        archive = Some(PathBuf::from(
                            args.get(i + 1).ok_or("--archive requires a value")?,
                        ));
                        i += 2;
                    }
                    "--levels" => {
                        levels = PathBuf::from(args.get(i + 1).ok_or("--levels requires a value")?);
                        i += 2;
                    }
                    "--recipe" => {
                        recipe = PathBuf::from(args.get(i + 1).ok_or("--recipe requires a value")?);
                        i += 2;
                    }
                    "--skin" => {
                        skin = PathBuf::from(args.get(i + 1).ok_or("--skin requires a value")?);
                        i += 2;
                    }
                    "--clean" => {
                        clean = true;
                        i += 1;
                    }
                    other => return Err(format!("unrecognized argument: {other}")),
                }
            }
            let out_dir = out.ok_or("cook requires --out DIR")?;
            let abs_out = if out_dir.is_absolute() {
                out_dir
            } else {
                std::env::current_dir()
                    .map_err(|e| e.to_string())?
                    .join(out_dir)
            };
            let report = svc
                .cook(
                    &PLAN,
                    &CookOptions {
                        out_dir: abs_out.clone(),
                        levels_dir: levels,
                        recipe_path: recipe,
                        skin_path: skin,
                        archive_dir: archive,
                        clean,
                    },
                )
                .map_err(|e| e.to_string())?;
            println!(
                "Cooked {} entries at {}",
                report.entry_count,
                abs_out.display()
            );
        }
        "character-assets" => {
            let mut repo_root = PathBuf::from(".");
            let mut examples_dir =
                PathBuf::from("src/rust/applications/forge-game-scout/assets/art");
            let mut output_dir =
                PathBuf::from("src/rust/applications/forge-portal-web/design/characters");
            let mut i = 0;
            while i < args.len() {
                match args[i].as_str() {
                    "--repo-root" => {
                        repo_root =
                            PathBuf::from(args.get(i + 1).ok_or("--repo-root requires a value")?);
                        i += 2;
                    }
                    "--examples-dir" => {
                        examples_dir = PathBuf::from(
                            args.get(i + 1).ok_or("--examples-dir requires a value")?,
                        );
                        i += 2;
                    }
                    "--out" => {
                        output_dir =
                            PathBuf::from(args.get(i + 1).ok_or("--out requires a value")?);
                        i += 2;
                    }
                    other => return Err(format!("unrecognized argument: {other}")),
                }
            }
            let (fs, process) = svc.ports();
            let report = build_character_showcase(
                fs,
                process,
                &CharacterShowcaseOptions {
                    repo_root,
                    examples_dir,
                    output_dir,
                },
            )
            .map_err(|e| e.to_string())?;
            println!(
                "Exported {} existing Scout clips ({} frames)",
                report.clip_count, report.frame_count
            );
        }
        other => return Err(format!("unknown subcommand: {other}")),
    }
    Ok(())
}

pub fn main_entry() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("forge-scout-cook: {err}");
            ExitCode::from(1)
        }
    }
}
