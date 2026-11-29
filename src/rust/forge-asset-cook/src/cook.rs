//! Game asset cooker (`cook.py`) and Scout character showcase exporter (`build_assets.py`).

use crate::error::CookError;
use crate::illustrated::{export_illustrated, load_skin, paint_frame, render_sheet, XmlElem};
use crate::json_strict::{canonical_json_bytes, parse_unique_json, sha256_hex};
use crate::level::{body_collider, motion_timing, normalize_jump, parse_level_json, LevelData};
use crate::png::{canonical_png, parse_png_dimensions};
use crate::ports::{AssetFsRequest, AssetFsResponse, RasterProcRequest, RasterProcResponse};
use crate::raster::{rgba_palette, Raster};
use crate::recipe::{
    frame_hitboxes, frame_poses, is_identifier, parse_recipe_json, visible_layers, Frame, Recipe,
};
use forge_core::io_client::IoClient;
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

pub const ATLAS_ID: &str = "scout-atlas";
pub const IMAGE_ID: &str = "scout-atlas-image";
pub const ATLAS_PATH: &str = "atlas/manifest.json";
pub const IMAGE_PATH: &str = "atlas/sheet.png";
pub const ATLAS_SCALE: u32 = 4;
const SHOWCASE_VIEWS: [&str; 4] = ["idle", "front", "back", "ladder"];
const SHOWCASE_BG: &str = "#121721";
const COOKER_FORMAT_VERSION: &str = "forge-asset-cook-v1";

/// Options for one `cook_assets` run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CookOptions {
    pub out_dir: PathBuf,
    pub levels_dir: PathBuf,
    pub recipe_path: PathBuf,
    pub skin_path: PathBuf,
    pub archive_dir: Option<PathBuf>,
    pub clean: bool,
}

/// Summary of a completed `cook_assets` run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CookReport {
    pub entry_count: usize,
    pub generation_id: String,
    pub reused_atlas: bool,
}

/// Options for `build_character_showcase` (replaces `build_assets.py`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CharacterShowcaseOptions {
    pub repo_root: PathBuf,
    pub examples_dir: PathBuf,
    pub output_dir: PathBuf,
}

/// Summary of a completed `build_character_showcase` run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CharacterShowcaseReport {
    pub clip_count: usize,
    pub frame_count: usize,
}

/// Compute cumulative centisecond GIF delays matching `build_assets.py:gif_delays`.
pub fn gif_delays(frames: &[Frame]) -> Result<Vec<i32>, CookError> {
    let mut elapsed: i32 = 0;
    let mut previous: i32 = 0;
    let mut delays = Vec::with_capacity(frames.len());
    for frame in frames {
        elapsed += frame.duration_ms;
        let rounded = (elapsed + 5) / 10;
        let delay = rounded - previous;
        if delay < 1 {
            return Err(CookError::Recipe(
                "GIF frame delay must be at least 1 centisecond".into(),
            ));
        }
        delays.push(delay);
        previous = rounded;
    }
    Ok(delays)
}

/// Cook levels and 4x Scout illustrated atlas, optionally archive levels, and atomically publish.
pub fn cook_assets<F, P>(
    fs: &F,
    proc_client: &P,
    opts: &CookOptions,
) -> Result<CookReport, CookError>
where
    F: IoClient<Request = AssetFsRequest, Response = AssetFsResponse, Error = CookError>,
    P: IoClient<Request = RasterProcRequest, Response = RasterProcResponse, Error = CookError>,
{
    let output = &opts.out_dir;
    let output_name = output
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| CookError::Config("output path must have a file name".into()))?;
    let output_parent = output.parent().unwrap_or_else(|| Path::new("."));
    let generations = output_parent.join(format!(".{output_name}-generations"));
    if is_symlink(fs, &generations)? {
        return Err(CookError::Io(format!(
            "{}: expected a real generation directory",
            generations.display()
        )));
    }
    let previous = published_directory(fs, output, &generations)?;

    if !is_dir(fs, &opts.levels_dir)? {
        return Err(CookError::Level(format!(
            "{}: expected a level source directory",
            opts.levels_dir.display()
        )));
    }
    let level_entries: Vec<String> = list_dir(fs, &opts.levels_dir)?
        .into_iter()
        .filter(|name| name.ends_with(".json"))
        .collect();
    if level_entries.is_empty() || level_entries.len() > 64 {
        return Err(CookError::Level("expected 1..64 authored levels".into()));
    }

    let mut levels: BTreeMap<String, LevelData> = BTreeMap::new();
    for file_name in level_entries {
        let path = opts.levels_dir.join(&file_name);
        let raw_bytes = read_bytes(fs, &path)?;
        let raw = std::str::from_utf8(&raw_bytes)
            .map_err(|_| CookError::Level(format!("{file_name}: invalid UTF-8")))?;
        let stem = file_name.strip_suffix(".json").unwrap_or(&file_name);
        let level = parse_level_json(raw, &file_name, stem)?;
        if level.atlas != ATLAS_ID || level.id == ATLAS_ID || level.id == IMAGE_ID {
            return Err(CookError::Level(format!(
                "{}: invalid level ID or unresolved atlas dependency",
                path.display()
            )));
        }
        levels.insert(level.id.clone(), level);
    }

    fs.execute(AssetFsRequest::CreateDirAll(generations.clone()))?;
    let workspace = create_temp_dir(fs, &generations, ".cook-")?;
    let result = (|| -> Result<CookReport, CookError> {
        let (settings, timing, normalized_recipe) = prepare_atlas(fs, opts, &workspace)?;
        let cache_dir = if opts.clean {
            None
        } else {
            previous.as_deref()
        };
        let (atlas_manifest_bytes, atlas_png_bytes, reused_atlas) = cook_atlas(
            fs,
            proc_client,
            &workspace,
            cache_dir,
            &settings,
            &normalized_recipe,
        )?;
        let atlas_val: Value = serde_json::from_slice(&atlas_manifest_bytes)
            .map_err(|e| CookError::Recipe(format!("cooked atlas JSON invalid: {e}")))?;
        let collider = body_collider(&atlas_val)?;

        let mut entries = Map::new();
        entries.insert(
            ATLAS_ID.to_string(),
            manifest_entry("atlas", ATLAS_PATH, &atlas_manifest_bytes, &[IMAGE_ID], &[]),
        );
        entries.insert(
            IMAGE_ID.to_string(),
            manifest_entry("image", IMAGE_PATH, &atlas_png_bytes, &[], &[]),
        );

        let mut artifacts: BTreeMap<String, Vec<u8>> = BTreeMap::new();
        artifacts.insert(ATLAS_PATH.to_string(), atlas_manifest_bytes);
        artifacts.insert(IMAGE_PATH.to_string(), atlas_png_bytes);

        let mut level_sources = Map::new();
        for (level_id, level) in &levels {
            let level_val =
                serde_json::to_value(level).map_err(|e| CookError::Level(e.to_string()))?;
            level_sources.insert(
                level_id.clone(),
                Value::String(sha256_hex(&canonical_json_bytes(&level_val))),
            );
            let mut cooked_level = level_val.as_object().cloned().unwrap_or_default();
            cooked_level.insert(
                "timing".to_string(),
                serde_json::to_value(&timing).map_err(|e| CookError::Level(e.to_string()))?,
            );
            cooked_level.insert(
                "collider".to_string(),
                serde_json::to_value(collider).map_err(|e| CookError::Level(e.to_string()))?,
            );
            let data = canonical_json_bytes(&Value::Object(cooked_level));
            let path = format!("levels/{level_id}.json");
            entries.insert(
                level_id.clone(),
                manifest_entry("level", &path, &data, &[], &[ATLAS_ID]),
            );
            artifacts.insert(path, data);
        }

        let entry_count = entries.len();
        artifacts.insert(
            "manifest.json".to_string(),
            canonical_json_bytes(&json!({ "version": 1, "entries": entries })),
        );
        artifacts.insert(
            "cook-state.json".to_string(),
            canonical_json_bytes(&json!({
                "version": 1,
                "levels": level_sources,
                "atlas": settings,
            })),
        );

        if let Some(archive_root) = &opts.archive_dir {
            archive_levels(fs, archive_root, &artifacts)?;
        }
        let generation_id = publish(fs, output, &generations, &workspace, &artifacts)?;
        Ok(CookReport {
            entry_count,
            generation_id,
            reused_atlas,
        })
    })();
    let _ = fs.execute(AssetFsRequest::RemoveDirAll(workspace));
    result
}

type PreparedAtlas = (Value, BTreeMap<String, Vec<i32>>, Recipe);

fn prepare_atlas<F>(
    fs: &F,
    opts: &CookOptions,
    workspace: &Path,
) -> Result<PreparedAtlas, CookError>
where
    F: IoClient<Request = AssetFsRequest, Response = AssetFsResponse, Error = CookError>,
{
    let recipe_bytes = read_bytes(fs, &opts.recipe_path)?;
    if recipe_bytes.len() > 4 * 1024 * 1024 {
        return Err(CookError::Recipe("recipe exceeds 4 MiB".into()));
    }
    let recipe_str = std::str::from_utf8(&recipe_bytes)
        .map_err(|_| CookError::Recipe("recipe must be valid UTF-8".into()))?;
    let mut recipe_val = parse_unique_json(recipe_str)?;
    let _ = parse_recipe_json(recipe_str)?;

    let skin_bytes = read_bytes(fs, &opts.skin_path)?;
    if skin_bytes.len() > 1_048_576 {
        return Err(CookError::Recipe("Scout skin exceeds 1 MiB".into()));
    }
    let skin_str = std::str::from_utf8(&skin_bytes)
        .map_err(|_| CookError::Recipe("Scout skin must be valid UTF-8".into()))?;
    let mut skin_val = parse_unique_json(skin_str)?;

    let clips_map = recipe_val
        .as_object()
        .and_then(|o| o.get("clips"))
        .and_then(Value::as_object)
        .ok_or_else(|| CookError::Recipe("Scout recipe: expected clips".into()))?;
    let timing = motion_timing(clips_map)?;

    let mut sources = Map::new();
    sources.insert(
        "recipe".to_string(),
        Value::String(sha256_hex(&canonical_json_bytes(&recipe_val))),
    );
    sources.insert(
        "skin".to_string(),
        Value::String(sha256_hex(&canonical_json_bytes(&skin_val))),
    );
    sources.insert(
        "cooker_format".to_string(),
        Value::String(COOKER_FORMAT_VERSION.to_string()),
    );

    let thumb_path = resolve_exe(fs, "gdk-pixbuf-thumbnailer")?.ok_or_else(|| {
        CookError::Process("illustrated atlas export requires gdk-pixbuf-thumbnailer".into())
    })?;
    sources.insert(
        "gdk-pixbuf-thumbnailer".to_string(),
        Value::String(sha256_hex(&read_bytes(fs, &thumb_path)?)),
    );
    let (im_name, im_path) = match resolve_exe(fs, "magick")? {
        Some(p) => ("magick", p),
        None => match resolve_exe(fs, "convert")? {
            Some(p) => ("convert", p),
            None => {
                return Err(CookError::Process(
                    "illustrated atlas export requires convert".into(),
                ));
            }
        },
    };
    sources.insert(
        im_name.to_string(),
        Value::String(sha256_hex(&read_bytes(fs, &im_path)?)),
    );

    let skin_dir = opts.skin_path.parent().unwrap_or_else(|| Path::new("."));
    let views_obj = skin_val
        .as_object_mut()
        .and_then(|o| o.get_mut("views"))
        .and_then(Value::as_object_mut)
        .filter(|v| !v.is_empty())
        .ok_or_else(|| CookError::Recipe("Scout skin: expected named SVG views".into()))?;
    let view_keys: Vec<String> = views_obj.keys().cloned().collect();
    for name in view_keys {
        if !is_identifier(&name) {
            return Err(CookError::Recipe(
                "Scout skin: invalid view name or path".into(),
            ));
        }
        let rel = views_obj[&name]
            .as_str()
            .ok_or_else(|| CookError::Recipe("Scout skin: invalid view name or path".into()))?;
        let image = read_bytes(fs, &skin_dir.join(rel))?;
        if image.len() > 1024 * 1024 {
            return Err(CookError::Recipe(format!(
                "Scout skin view {name}: exceeds 1 MiB"
            )));
        }
        sources.insert(format!("view:{name}"), Value::String(sha256_hex(&image)));
        fs.execute(AssetFsRequest::WriteBytes {
            path: workspace.join(format!("{name}.svg")),
            bytes: image,
        })?;
        views_obj.insert(name.clone(), Value::String(format!("{name}.svg")));
    }

    normalize_jump(&mut recipe_val)?;
    let norm_recipe_bytes = canonical_json_bytes(&recipe_val);
    let norm_recipe_str = std::str::from_utf8(&norm_recipe_bytes)
        .map_err(|_| CookError::Recipe("normalized recipe UTF-8 error".into()))?;
    let normalized_recipe = parse_recipe_json(norm_recipe_str)?;

    fs.execute(AssetFsRequest::WriteBytes {
        path: workspace.join("recipe.json"),
        bytes: norm_recipe_bytes.clone(),
    })?;
    fs.execute(AssetFsRequest::WriteBytes {
        path: workspace.join("skin.json"),
        bytes: canonical_json_bytes(&skin_val),
    })?;

    let settings = json!({
        "inputs": sources,
        "scale": ATLAS_SCALE,
        "jump_root": "physics",
        "runtime_recipe": sha256_hex(&norm_recipe_bytes),
        "cooker": COOKER_FORMAT_VERSION,
    });
    Ok((settings, timing, normalized_recipe))
}

fn cook_atlas<F, P>(
    fs: &F,
    proc_client: &P,
    workspace: &Path,
    previous: Option<&Path>,
    settings: &Value,
    normalized_recipe: &Recipe,
) -> Result<(Vec<u8>, Vec<u8>, bool), CookError>
where
    F: IoClient<Request = AssetFsRequest, Response = AssetFsResponse, Error = CookError>,
    P: IoClient<Request = RasterProcRequest, Response = RasterProcResponse, Error = CookError>,
{
    if let Some(prev) = previous {
        if let Some((manifest_bytes, png_bytes)) = try_atlas_cache(fs, prev, settings) {
            return Ok((manifest_bytes, png_bytes, true));
        }
    }

    let export_dir = workspace.join("export");
    let exported = export_illustrated(
        fs,
        proc_client,
        normalized_recipe,
        &workspace.join("skin.json"),
        ATLAS_SCALE,
        &export_dir,
    )?;
    let atlas = &exported.manifest;
    if atlas.get("version").and_then(Value::as_u64) != Some(2)
        || atlas.get("image").and_then(Value::as_str) != Some("sheet.png")
        || atlas.get("atlas_scale").and_then(Value::as_u64) != Some(u64::from(ATLAS_SCALE))
    {
        return Err(CookError::Recipe(
            "Scout atlas export did not produce the scaled v2 manifest".into(),
        ));
    }
    let raw_png = read_bytes(fs, &export_dir.join("sheet.png"))?;
    let canon_png = canonical_png(&raw_png)?;
    Ok((canonical_json_bytes(atlas), canon_png, false))
}

fn try_atlas_cache<F>(fs: &F, previous: &Path, settings: &Value) -> Option<(Vec<u8>, Vec<u8>)>
where
    F: IoClient<Request = AssetFsRequest, Response = AssetFsResponse, Error = CookError>,
{
    let state_bytes = read_bytes(fs, &previous.join("cook-state.json")).ok()?;
    let manifest_bytes = read_bytes(fs, &previous.join("manifest.json")).ok()?;
    let state: Value = parse_unique_json(std::str::from_utf8(&state_bytes).ok()?).ok()?;
    let manifest: Value = parse_unique_json(std::str::from_utf8(&manifest_bytes).ok()?).ok()?;
    if state.get("atlas") != Some(settings) {
        return None;
    }
    let atlas_bytes = read_bytes(fs, &previous.join(ATLAS_PATH)).ok()?;
    let image_bytes = read_bytes(fs, &previous.join(IMAGE_PATH)).ok()?;
    let atlas_sha = manifest.pointer("/entries/scout-atlas/sha256")?.as_str()?;
    let image_sha = manifest
        .pointer("/entries/scout-atlas-image/sha256")?
        .as_str()?;
    if sha256_hex(&atlas_bytes) == atlas_sha && sha256_hex(&image_bytes) == image_sha {
        Some((atlas_bytes, image_bytes))
    } else {
        None
    }
}

fn published_directory<F>(
    fs: &F,
    output: &Path,
    generations: &Path,
) -> Result<Option<PathBuf>, CookError>
where
    F: IoClient<Request = AssetFsRequest, Response = AssetFsResponse, Error = CookError>,
{
    if is_symlink(fs, output)? {
        let target = match fs.execute(AssetFsRequest::ReadLink(output.to_path_buf()))? {
            AssetFsResponse::Path(p) => p,
            _ => return Err(CookError::Io("unexpected ReadLink response".into())),
        };
        let gen_name = generations.file_name();
        let target_parent_ok = target.parent().and_then(|p| p.file_name()) == gen_name
            && target.parent().map(|p| p.components().count()) == Some(1);
        let target_hash_ok = target
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|s| {
                s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
            });
        if !target_parent_ok || !target_hash_ok {
            return Err(CookError::Io(format!(
                "{}: expected a cooker-owned output symlink",
                output.display()
            )));
        }
        let dir = output
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join(&target);
        if is_symlink(fs, &dir)? || !is_dir(fs, &dir)? {
            return Err(CookError::Io(format!(
                "{}: published generation is missing",
                output.display()
            )));
        }
        return Ok(Some(dir));
    }
    if exists(fs, output)? && (!is_dir(fs, output)? || !list_dir(fs, output)?.is_empty()) {
        return Err(CookError::Io(format!(
            "{}: expected an empty directory or a cooker-owned symlink",
            output.display()
        )));
    }
    Ok(None)
}

fn publish<F>(
    fs: &F,
    output: &Path,
    generations: &Path,
    workspace: &Path,
    artifacts: &BTreeMap<String, Vec<u8>>,
) -> Result<String, CookError>
where
    F: IoClient<Request = AssetFsRequest, Response = AssetFsResponse, Error = CookError>,
{
    let mut digest_map = Map::new();
    for (path, data) in artifacts {
        digest_map.insert(path.clone(), Value::String(sha256_hex(data)));
    }
    let generation_id = sha256_hex(&canonical_json_bytes(&Value::Object(digest_map)));
    let bundle = workspace.join("bundle");
    for (name, data) in artifacts {
        fs.execute(AssetFsRequest::WriteBytes {
            path: bundle.join(name),
            bytes: data.clone(),
        })?;
    }
    let destination = generations.join(&generation_id);
    if fs
        .execute(AssetFsRequest::Rename {
            from: bundle,
            to: destination.clone(),
        })
        .is_err()
    {
        if is_symlink(fs, &destination)? || !is_dir(fs, &destination)? {
            return Err(CookError::Io(format!(
                "{}: failed to publish generation",
                destination.display()
            )));
        }
        for (name, data) in artifacts {
            if read_bytes(fs, &destination.join(name))? != *data {
                return Err(CookError::Io(format!(
                    "{}: published generation bytes differ",
                    destination.display()
                )));
            }
        }
    }

    let gen_name = generations
        .file_name()
        .ok_or_else(|| CookError::Io("invalid generations path".into()))?;
    let pointer = workspace.join("pointer");
    fs.execute(AssetFsRequest::SymlinkDir {
        target: PathBuf::from(gen_name).join(&generation_id),
        link: pointer.clone(),
    })?;
    if is_dir(fs, output)? && !is_symlink(fs, output)? {
        let _ = fs.execute(AssetFsRequest::RemoveDir(output.to_path_buf()));
    }
    fs.execute(AssetFsRequest::Rename {
        from: pointer,
        to: output.to_path_buf(),
    })?;
    Ok(generation_id)
}

fn archive_levels<F>(
    fs: &F,
    root: &Path,
    artifacts: &BTreeMap<String, Vec<u8>>,
) -> Result<(), CookError>
where
    F: IoClient<Request = AssetFsRequest, Response = AssetFsResponse, Error = CookError>,
{
    fs.execute(AssetFsRequest::CreateDirAll(root.to_path_buf()))?;
    if is_symlink(fs, root)? {
        return Err(CookError::Io(format!(
            "{}: expected a real archive directory",
            root.display()
        )));
    }
    let manifest = &artifacts["manifest.json"];
    let destination = root.join(sha256_hex(manifest));
    let mut retained: BTreeMap<&str, &[u8]> = BTreeMap::new();
    retained.insert("manifest.json", manifest.as_slice());
    for (name, data) in artifacts {
        if name.starts_with("levels/") {
            retained.insert(name.as_str(), data.as_slice());
        }
    }
    let temp = create_temp_dir(fs, root, ".archive-")?;
    let outcome = (|| -> Result<(), CookError> {
        let bundle = temp.join("generation");
        for (name, data) in &retained {
            fs.execute(AssetFsRequest::WriteBytes {
                path: bundle.join(name),
                bytes: data.to_vec(),
            })?;
        }
        if fs
            .execute(AssetFsRequest::Rename {
                from: bundle,
                to: destination.clone(),
            })
            .is_err()
        {
            if is_symlink(fs, &destination)? || !is_dir(fs, &destination)? {
                return Err(CookError::Io(format!(
                    "{}: failed to write archive generation",
                    destination.display()
                )));
            }
            for (name, data) in &retained {
                if read_bytes(fs, &destination.join(name))? != *data {
                    return Err(CookError::Io(format!(
                        "{}: archived generation bytes differ",
                        destination.display()
                    )));
                }
            }
        }
        Ok(())
    })();
    let _ = fs.execute(AssetFsRequest::RemoveDirAll(temp));
    outcome
}

fn manifest_entry(
    kind: &str,
    path: &str,
    data: &[u8],
    dependencies: &[&str],
    optional: &[&str],
) -> Value {
    json!({
        "kind": kind,
        "path": path,
        "sha256": sha256_hex(data),
        "dependencies": dependencies,
        "optional_dependencies": optional,
    })
}

/// Export Scout portal character showcase assets (port of `build_assets.py`).
pub fn build_character_showcase<F, P>(
    fs: &F,
    proc_client: &P,
    opts: &CharacterShowcaseOptions,
) -> Result<CharacterShowcaseReport, CookError>
where
    F: IoClient<Request = AssetFsRequest, Response = AssetFsResponse, Error = CookError>,
    P: IoClient<Request = RasterProcRequest, Response = RasterProcResponse, Error = CookError>,
{
    let recipe_path = opts.examples_dir.join("room-one-scout.json");
    let skin_path = opts.examples_dir.join("room-one-scout-illustrated.json");
    let recipe_bytes = read_bytes(fs, &recipe_path)?;
    let recipe_str = std::str::from_utf8(&recipe_bytes)
        .map_err(|_| CookError::Recipe("Scout recipe invalid UTF-8".into()))?;
    let recipe = parse_recipe_json(recipe_str)?;
    if recipe.clips.len() != 16 || recipe.total_frames() != 103 {
        return Err(CookError::Recipe(format!(
            "expected 16 Scout clips / 103 frames, found {} / {}",
            recipe.clips.len(),
            recipe.total_frames()
        )));
    }

    fs.execute(AssetFsRequest::CreateDirAll(opts.output_dir.join("clips")))?;
    write_pixel_idle(
        fs,
        &recipe,
        "greybox",
        &opts.output_dir.join("mannequin-idle.png"),
    )?;
    write_pixel_idle(
        fs,
        &recipe,
        "final",
        &opts.output_dir.join("pixel-idle.png"),
    )?;
    for view in SHOWCASE_VIEWS {
        fs.execute(AssetFsRequest::CopyFile {
            from: opts
                .examples_dir
                .join(format!("room-one-scout-illustrated-{view}.svg")),
            to: opts
                .output_dir
                .join(format!("scout-illustrated-{view}.svg")),
        })?;
    }

    let temp = create_temp_dir(fs, &opts.output_dir, ".scout-showcase-")?;
    let result = (|| -> Result<CharacterShowcaseReport, CookError> {
        let atlas_dir = temp.join("atlas");
        let exported = export_illustrated(fs, proc_client, &recipe, &skin_path, 4, &atlas_dir)?;
        let mut manifest = exported.manifest;
        verify_showcase_manifest(&recipe, &manifest)?;
        if let Some(obj) = manifest.as_object_mut() {
            obj.insert(
                "image".to_string(),
                Value::String("illustrated-sheet.png".to_string()),
            );
        }
        fs.execute(AssetFsRequest::CopyFile {
            from: atlas_dir.join("sheet.png"),
            to: opts.output_dir.join("illustrated-sheet.png"),
        })?;
        let mut manifest_json = serde_json::to_string_pretty(&manifest)
            .map_err(|e| CookError::Recipe(e.to_string()))?;
        manifest_json.push('\n');
        fs.execute(AssetFsRequest::WriteBytes {
            path: opts.output_dir.join("illustrated-manifest.json"),
            bytes: manifest_json.into_bytes(),
        })?;

        let convert = match resolve_exe(fs, "magick")? {
            Some(p) => Some(p),
            None => resolve_exe(fs, "convert")?,
        }
        .ok_or_else(|| {
            CookError::Process(
                "Existing ImageMagick is required; this exporter installs nothing".into(),
            )
        })?;

        let mut clip_records = Vec::with_capacity(recipe.clips.len());
        for (clip_name, frames) in &recipe.clips {
            let png = opts
                .output_dir
                .join("clips")
                .join(format!("{clip_name}.png"));
            let gif = opts
                .output_dir
                .join("clips")
                .join(format!("{clip_name}.gif"));
            let size = export_clip_ribbon(
                fs,
                proc_client,
                &recipe,
                &skin_path,
                clip_name,
                frames,
                &png,
                &temp,
            )?;
            let dims = parse_png_dimensions(&read_bytes(fs, &png)?)?;
            if [dims.0, dims.1] != size {
                return Err(CookError::Png(format!(
                    "clip {clip_name} ribbon dimensions mismatch"
                )));
            }
            let delays =
                export_animated_gif(proc_client, &convert, clip_name, frames, &png, &gif, &temp)?;
            let total_ms: i32 = frames.iter().map(|f| f.duration_ms).sum();
            let frame_durs: Vec<i32> = frames.iter().map(|f| f.duration_ms).collect();
            clip_records.push(json!({
                "id": clip_name,
                "frame_count": frames.len(),
                "duration_ms": total_ms,
                "frame_durations_ms": frame_durs,
                "gif_delays_centiseconds": delays,
                "strip": format!("clips/{clip_name}.png"),
                "motion_preview": format!("clips/{clip_name}.gif"),
                "strip_size": size,
            }));
        }

        let mut sources = Map::new();
        let mut src_paths = vec![recipe_path.clone(), skin_path.clone()];
        for view in SHOWCASE_VIEWS {
            src_paths.push(
                opts.examples_dir
                    .join(format!("room-one-scout-illustrated-{view}.svg")),
            );
        }
        for path in &src_paths {
            let rel = path
                .strip_prefix(&opts.repo_root)
                .unwrap_or(path)
                .to_string_lossy()
                .replace('\\', "/");
            sources.insert(rel, Value::String(sha256_hex(&read_bytes(fs, path)?)));
        }

        let report = json!({
            "schema_version": 1,
            "logical_frame_size": [32, 44],
            "atlas_frame_size": [128, 176],
            "atlas_scale": 4,
            "pivot": [13, 41],
            "atlas_pivot": [52, 164],
            "clip_count": 16,
            "frame_count": 103,
            "gif_preview": {
                "background": SHOWCASE_BG,
                "timing": "cumulative centisecond rounding; at most 5 ms timeline error",
                "note": "Motion preview only; PNG/SVG and the atlas manifest are the authoritative art/timing contract.",
            },
            "sources": sources,
            "clips": clip_records,
        });
        let mut report_json =
            serde_json::to_string_pretty(&report).map_err(|e| CookError::Recipe(e.to_string()))?;
        report_json.push('\n');
        fs.execute(AssetFsRequest::WriteBytes {
            path: opts.output_dir.join("showcase-manifest.json"),
            bytes: report_json.into_bytes(),
        })?;
        Ok(CharacterShowcaseReport {
            clip_count: recipe.clips.len(),
            frame_count: recipe.total_frames(),
        })
    })();
    let _ = fs.execute(AssetFsRequest::RemoveDirAll(temp));
    result
}

fn write_pixel_idle<F>(fs: &F, recipe: &Recipe, stage: &str, dest: &Path) -> Result<(), CookError>
where
    F: IoClient<Request = AssetFsRequest, Response = AssetFsResponse, Error = CookError>,
{
    let frame = recipe
        .clip("idle")
        .and_then(|f| f.first())
        .ok_or_else(|| CookError::Recipe("missing idle clip".into()))?;
    let poses = frame_poses(recipe, frame, true)?;
    let palette = rgba_palette(recipe);
    let mut image = Raster::new(recipe.canvas.width, recipe.canvas.height);
    for layer in visible_layers(recipe, stage, None, frame.view.as_deref())? {
        for op in &layer.draw {
            image.draw(op, poses[&layer.part], &palette);
        }
    }
    fs.execute(AssetFsRequest::WriteBytes {
        path: dest.to_path_buf(),
        bytes: image.encode_png()?,
    })?;
    Ok(())
}

fn verify_showcase_manifest(recipe: &Recipe, manifest: &Value) -> Result<(), CookError> {
    if manifest.get("version").and_then(Value::as_u64) != Some(2)
        || manifest.get("atlas_scale").and_then(Value::as_u64) != Some(4)
        || manifest.get("logical_frame_size") != Some(&json!([32, 44]))
        || manifest.get("frame_size") != Some(&json!([128, 176]))
        || manifest.get("pivot") != Some(&json!([13, 41]))
        || manifest.get("atlas_pivot") != Some(&json!([52, 164]))
    {
        return Err(CookError::Recipe(
            "Scout illustrated manifest metadata mismatch".into(),
        ));
    }
    let clips = manifest
        .get("clips")
        .and_then(Value::as_object)
        .ok_or_else(|| CookError::Recipe("missing clips in manifest".into()))?;
    for (clip, frames) in &recipe.clips {
        let exported = clips
            .get(clip)
            .and_then(Value::as_array)
            .ok_or_else(|| CookError::Recipe(format!("manifest missing clip {clip}")))?;
        if exported.len() != frames.len() {
            return Err(CookError::Recipe(format!(
                "clip {clip} frame count mismatch"
            )));
        }
        for (orig, rendered) in frames.iter().zip(exported.iter()) {
            let expected_hb =
                serde_json::to_value(frame_hitboxes(orig, &frame_poses(recipe, orig, true)?))
                    .map_err(|e| CookError::Recipe(e.to_string()))?;
            if rendered.get("duration_ms").and_then(Value::as_i64)
                != Some(i64::from(orig.duration_ms))
                || rendered.get("hitboxes") != Some(&expected_hb)
            {
                return Err(CookError::Recipe(format!(
                    "clip {clip} frame metadata mismatch"
                )));
            }
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn export_clip_ribbon<F, P>(
    fs: &F,
    proc_client: &P,
    recipe: &Recipe,
    skin_path: &Path,
    clip: &str,
    frames: &[Frame],
    destination: &Path,
    temp: &Path,
) -> Result<[u32; 2], CookError>
where
    F: IoClient<Request = AssetFsRequest, Response = AssetFsResponse, Error = CookError>,
    P: IoClient<Request = RasterProcRequest, Response = RasterProcResponse, Error = CookError>,
{
    let w = recipe.canvas.width as u32;
    let h = recipe.canvas.height as u32;
    let logical = [w * frames.len() as u32, h];
    let scaled = [logical[0] * 4, logical[1] * 4];
    let working = [scaled[0] * 2, scaled[1] * 2];

    let mut defs_children = Vec::new();
    let loaded = load_skin(fs, skin_path, recipe, &mut defs_children)?;
    let mut sheet = XmlElem {
        tag: "svg".into(),
        attrs: vec![
            ("xmlns".into(), "http://www.w3.org/2000/svg".into()),
            ("xmlns:xlink".into(), "http://www.w3.org/1999/xlink".into()),
            ("width".into(), working[0].to_string()),
            ("height".into(), working[1].to_string()),
            (
                "viewBox".into(),
                format!("0 0 {} {}", logical[0], logical[1]),
            ),
        ],
        children: vec![XmlElem {
            tag: "defs".into(),
            attrs: Vec::new(),
            children: defs_children,
        }],
    };
    let empty = BTreeSet::new();
    for (idx, frame) in frames.iter().enumerate() {
        let view_name = frame.view.as_deref().unwrap_or("side");
        let view = loaded.views.get(view_name).ok_or_else(|| {
            CookError::Recipe(format!("illustrated skin missing view '{view_name}'"))
        })?;
        let poses = frame_poses(recipe, frame, false)?;
        let g = loaded.grips.get(&(clip.to_string(), idx)).unwrap_or(&empty);
        let hid = loaded
            .hidden
            .get(&(clip.to_string(), idx))
            .unwrap_or(&empty);
        paint_frame(
            &mut sheet,
            ((idx as u32 * w) as i32, 0),
            (w as i32, h as i32),
            view,
            &poses,
            g,
            hid,
        )?;
    }

    let mut svg = String::new();
    serialize_elem(&sheet, &mut svg);
    let svg_path = temp.join(format!("{clip}.svg"));
    fs.execute(AssetFsRequest::WriteBytes {
        path: svg_path.clone(),
        bytes: svg.into_bytes(),
    })?;
    render_sheet(
        fs,
        proc_client,
        &svg_path,
        &temp.join(format!("{clip}-working.png")),
        destination,
        working,
        scaled,
    )?;
    Ok(scaled)
}

fn serialize_elem(elem: &XmlElem, out: &mut String) {
    out.push('<');
    out.push_str(&elem.tag);
    for (k, v) in &elem.attrs {
        out.push(' ');
        out.push_str(k);
        out.push_str("=\"");
        for ch in v.chars() {
            match ch {
                '&' => out.push_str("&amp;"),
                '<' => out.push_str("&lt;"),
                '>' => out.push_str("&gt;"),
                '"' => out.push_str("&quot;"),
                _ => out.push(ch),
            }
        }
        out.push('"');
    }
    if elem.children.is_empty() {
        out.push_str("/>");
    } else {
        out.push('>');
        for c in &elem.children {
            serialize_elem(c, out);
        }
        out.push_str("</");
        out.push_str(&elem.tag);
        out.push('>');
    }
}

fn export_animated_gif<P>(
    proc_client: &P,
    convert: &Path,
    clip: &str,
    frames: &[Frame],
    strip: &Path,
    target: &Path,
    temp: &Path,
) -> Result<Vec<i32>, CookError>
where
    P: IoClient<Request = RasterProcRequest, Response = RasterProcResponse, Error = CookError>,
{
    let prog = convert.to_string_lossy().into_owned();
    let pattern = temp.join(format!("{clip}-frame-%02d.png"));
    let crop = proc_client.execute(RasterProcRequest {
        program: prog.clone(),
        args: vec![
            strip.to_string_lossy().into_owned(),
            "-crop".into(),
            "128x176".into(),
            "+repage".into(),
            pattern.to_string_lossy().into_owned(),
        ],
        env_overrides: BTreeMap::new(),
    })?;
    if crop.exit_code != 0 {
        return Err(CookError::Process(format!(
            "ImageMagick crop failed for {clip}: {}",
            crop.stderr.trim()
        )));
    }
    let delays = gif_delays(frames)?;
    let mut args = Vec::new();
    for (idx, delay) in delays.iter().enumerate() {
        args.push("-delay".into());
        args.push(delay.to_string());
        args.push(
            temp.join(format!("{clip}-frame-{idx:02}.png"))
                .to_string_lossy()
                .into_owned(),
        );
    }
    args.extend([
        "-background".into(),
        SHOWCASE_BG.into(),
        "-alpha".into(),
        "remove".into(),
        "-alpha".into(),
        "off".into(),
        "-dispose".into(),
        "none".into(),
        "-loop".into(),
        "0".into(),
        "-strip".into(),
        "-layers".into(),
        "Optimize".into(),
        target.to_string_lossy().into_owned(),
    ]);
    let gif_res = proc_client.execute(RasterProcRequest {
        program: prog,
        args,
        env_overrides: BTreeMap::new(),
    })?;
    if gif_res.exit_code != 0 {
        return Err(CookError::Process(format!(
            "ImageMagick GIF export failed for {clip}: {}",
            gif_res.stderr.trim()
        )));
    }
    Ok(delays)
}

fn read_bytes<F>(fs: &F, path: &Path) -> Result<Vec<u8>, CookError>
where
    F: IoClient<Request = AssetFsRequest, Response = AssetFsResponse, Error = CookError>,
{
    match fs.execute(AssetFsRequest::ReadBytes(path.to_path_buf()))? {
        AssetFsResponse::Bytes(b) => Ok(b),
        _ => Err(CookError::Io("unexpected ReadBytes response".into())),
    }
}

fn list_dir<F>(fs: &F, path: &Path) -> Result<Vec<String>, CookError>
where
    F: IoClient<Request = AssetFsRequest, Response = AssetFsResponse, Error = CookError>,
{
    match fs.execute(AssetFsRequest::ListDir(path.to_path_buf()))? {
        AssetFsResponse::Entries(e) => Ok(e),
        _ => Err(CookError::Io("unexpected ListDir response".into())),
    }
}

fn is_dir<F>(fs: &F, path: &Path) -> Result<bool, CookError>
where
    F: IoClient<Request = AssetFsRequest, Response = AssetFsResponse, Error = CookError>,
{
    match fs.execute(AssetFsRequest::IsDir(path.to_path_buf()))? {
        AssetFsResponse::Bool(v) => Ok(v),
        _ => Err(CookError::Io("unexpected IsDir response".into())),
    }
}

fn is_symlink<F>(fs: &F, path: &Path) -> Result<bool, CookError>
where
    F: IoClient<Request = AssetFsRequest, Response = AssetFsResponse, Error = CookError>,
{
    match fs.execute(AssetFsRequest::IsSymlink(path.to_path_buf()))? {
        AssetFsResponse::Bool(v) => Ok(v),
        _ => Err(CookError::Io("unexpected IsSymlink response".into())),
    }
}

fn exists<F>(fs: &F, path: &Path) -> Result<bool, CookError>
where
    F: IoClient<Request = AssetFsRequest, Response = AssetFsResponse, Error = CookError>,
{
    match fs.execute(AssetFsRequest::Exists(path.to_path_buf()))? {
        AssetFsResponse::Bool(v) => Ok(v),
        _ => Err(CookError::Io("unexpected Exists response".into())),
    }
}

fn resolve_exe<F>(fs: &F, name: &str) -> Result<Option<PathBuf>, CookError>
where
    F: IoClient<Request = AssetFsRequest, Response = AssetFsResponse, Error = CookError>,
{
    match fs.execute(AssetFsRequest::ResolveExecutable(name.to_string()))? {
        AssetFsResponse::OptionalPath(p) => Ok(p),
        _ => Err(CookError::Io(
            "unexpected ResolveExecutable response".into(),
        )),
    }
}

fn create_temp_dir<F>(fs: &F, parent: &Path, prefix: &str) -> Result<PathBuf, CookError>
where
    F: IoClient<Request = AssetFsRequest, Response = AssetFsResponse, Error = CookError>,
{
    match fs.execute(AssetFsRequest::CreateTempDir {
        parent: parent.to_path_buf(),
        prefix: prefix.to_string(),
    })? {
        AssetFsResponse::Path(p) => Ok(p),
        _ => Err(CookError::Io("unexpected CreateTempDir response".into())),
    }
}
