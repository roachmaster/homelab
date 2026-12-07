//! Cook, cache and atomically publish assets using a title-supplied plan.

use crate::error::CookError;
use crate::illustrated::export_illustrated;
use crate::json_strict::{canonical_json_bytes, parse_unique_json, sha256_hex};
use crate::png::canonical_png;
use crate::ports::{AssetFsRequest, AssetFsResponse, RasterProcRequest, RasterProcResponse};
use crate::recipe::{is_identifier, parse_recipe_json, Recipe};
use forge_core::io_client::IoClient;
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use super::fs_ops::{
    create_temp_dir, exists, is_dir, is_symlink, list_dir, read_bytes, resolve_exe,
};
use super::{AssetId, AssetManifest, AtlasSpec, CookOptions, CookPlan, CookReport};
const ATLAS_PATH: &str = "atlas/manifest.json";
const IMAGE_PATH: &str = "atlas/sheet.png";

/// Cook authored levels and an illustrated atlas with stable manifest IDs.
pub fn cook_assets<F, P>(
    fs: &F,
    proc_client: &P,
    plan: &CookPlan<'_>,
    opts: &CookOptions,
) -> Result<CookReport, CookError>
where
    F: IoClient<Request = AssetFsRequest, Response = AssetFsResponse, Error = CookError>,
    P: IoClient<Request = RasterProcRequest, Response = RasterProcResponse, Error = CookError>,
{
    let atlas_id = AssetId::new(plan.atlas.id)?;
    let image_id = AssetId::new(plan.atlas.image_id)?;
    if atlas_id == image_id || !(1..=8).contains(&plan.atlas.scale) {
        return Err(CookError::Config(
            "atlas and image need distinct IDs and a scale from 1 to 8".into(),
        ));
    }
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

    let mut levels: BTreeMap<AssetId, Map<String, Value>> = BTreeMap::new();
    for file_name in level_entries {
        let path = opts.levels_dir.join(&file_name);
        let raw_bytes = read_bytes(fs, &path)?;
        let raw = std::str::from_utf8(&raw_bytes)
            .map_err(|_| CookError::Level(format!("{file_name}: invalid UTF-8")))?;
        let stem = file_name.strip_suffix(".json").unwrap_or(&file_name);
        let level = plan.profile.read_level(raw, &file_name, stem)?;
        let id = AssetId::new(stem)?;
        if level.get("id").and_then(Value::as_str) != Some(stem)
            || level.get("atlas").and_then(Value::as_str) != Some(plan.atlas.id)
            || id == atlas_id
            || id == image_id
        {
            return Err(CookError::Level(format!(
                "{}: invalid level ID or unresolved atlas dependency",
                path.display()
            )));
        }
        levels.insert(id, level);
    }

    fs.execute(AssetFsRequest::CreateDirAll(generations.clone()))?;
    let workspace = create_temp_dir(fs, &generations, ".cook-")?;
    let result = (|| -> Result<CookReport, CookError> {
        let (settings, recipe_fields, normalized_recipe) =
            prepare_atlas(fs, plan, opts, &workspace)?;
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
            plan,
            &settings,
            &normalized_recipe,
        )?;
        let atlas_val: Value = serde_json::from_slice(&atlas_manifest_bytes)
            .map_err(|e| CookError::Recipe(format!("cooked atlas JSON invalid: {e}")))?;
        let atlas_fields = plan.profile.atlas_fields(&atlas_val)?;

        let mut manifest = AssetManifest::new();
        manifest.entries.insert(
            atlas_id.clone(),
            manifest_entry(
                "atlas",
                ATLAS_PATH,
                &atlas_manifest_bytes,
                &[plan.atlas.image_id],
                &[],
            ),
        );
        manifest.entries.insert(
            image_id.clone(),
            manifest_entry("image", IMAGE_PATH, &atlas_png_bytes, &[], &[]),
        );

        let mut artifacts: BTreeMap<String, Vec<u8>> = BTreeMap::new();
        artifacts.insert(ATLAS_PATH.to_string(), atlas_manifest_bytes);
        artifacts.insert(IMAGE_PATH.to_string(), atlas_png_bytes);

        let mut level_sources = Map::new();
        for (level_id, level) in &levels {
            let level_val = Value::Object(level.clone());
            level_sources.insert(
                level_id.as_str().to_owned(),
                Value::String(sha256_hex(&canonical_json_bytes(&level_val))),
            );
            let mut cooked_level = level.clone();
            cooked_level.extend(recipe_fields.clone());
            cooked_level.extend(atlas_fields.clone());
            let data = canonical_json_bytes(&Value::Object(cooked_level));
            let path = format!("levels/{}.json", level_id.as_str());
            manifest.entries.insert(
                level_id.clone(),
                manifest_entry("level", &path, &data, &[], &[plan.atlas.id]),
            );
            artifacts.insert(path, data);
        }

        let entry_count = manifest.entries.len();
        artifacts.insert("manifest.json".to_string(), manifest.canonical_bytes()?);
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

type PreparedAtlas = (Value, Map<String, Value>, Recipe);

pub(super) fn prepare_atlas<F>(
    fs: &F,
    plan: &CookPlan<'_>,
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
        return Err(CookError::Recipe("atlas skin exceeds 1 MiB".into()));
    }
    let skin_str = std::str::from_utf8(&skin_bytes)
        .map_err(|_| CookError::Recipe("atlas skin must be valid UTF-8".into()))?;
    let mut skin_val = parse_unique_json(skin_str)?;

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
        Value::String(plan.format_version.to_string()),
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
        .ok_or_else(|| CookError::Recipe("atlas skin: expected named SVG views".into()))?;
    let view_keys: Vec<String> = views_obj.keys().cloned().collect();
    for name in view_keys {
        if !is_identifier(&name) {
            return Err(CookError::Recipe(
                "atlas skin: invalid view name or path".into(),
            ));
        }
        let rel = views_obj[&name]
            .as_str()
            .ok_or_else(|| CookError::Recipe("atlas skin: invalid view name or path".into()))?;
        let image = read_bytes(fs, &skin_dir.join(rel))?;
        if image.len() > 1024 * 1024 {
            return Err(CookError::Recipe(format!(
                "atlas skin view {name}: exceeds 1 MiB"
            )));
        }
        sources.insert(format!("view:{name}"), Value::String(sha256_hex(&image)));
        fs.execute(AssetFsRequest::WriteBytes {
            path: workspace.join(format!("{name}.svg")),
            bytes: image,
        })?;
        views_obj.insert(name.clone(), Value::String(format!("{name}.svg")));
    }

    let recipe_fields = plan.profile.prepare_recipe(&mut recipe_val)?;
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

    let mut settings = json!({
        "inputs": sources,
        "scale": plan.atlas.scale,
        "runtime_recipe": sha256_hex(&norm_recipe_bytes),
        "cooker": plan.format_version,
    });
    let fields = settings
        .as_object_mut()
        .expect("constructed atlas settings object");
    for (name, value) in plan.profile.cache_settings() {
        if fields.insert(name, value).is_some() {
            return Err(CookError::Config(
                "profile collides with a reserved atlas setting".into(),
            ));
        }
    }
    Ok((settings, recipe_fields, normalized_recipe))
}

fn cook_atlas<F, P>(
    fs: &F,
    proc_client: &P,
    workspace: &Path,
    previous: Option<&Path>,
    plan: &CookPlan<'_>,
    settings: &Value,
    normalized_recipe: &Recipe,
) -> Result<(Vec<u8>, Vec<u8>, bool), CookError>
where
    F: IoClient<Request = AssetFsRequest, Response = AssetFsResponse, Error = CookError>,
    P: IoClient<Request = RasterProcRequest, Response = RasterProcResponse, Error = CookError>,
{
    if let Some(prev) = previous {
        if let Some((manifest_bytes, png_bytes)) = try_atlas_cache(fs, prev, plan.atlas, settings) {
            return Ok((manifest_bytes, png_bytes, true));
        }
    }

    let export_dir = workspace.join("export");
    let exported = export_illustrated(
        fs,
        proc_client,
        normalized_recipe,
        &workspace.join("skin.json"),
        plan.atlas.scale,
        &export_dir,
    )?;
    let atlas = &exported.manifest;
    if atlas.get("version").and_then(Value::as_u64) != Some(2)
        || atlas.get("image").and_then(Value::as_str) != Some("sheet.png")
        || atlas.get("atlas_scale").and_then(Value::as_u64) != Some(u64::from(plan.atlas.scale))
    {
        return Err(CookError::Recipe(
            "illustrated atlas export did not produce the scaled v2 manifest".into(),
        ));
    }
    let raw_png = read_bytes(fs, &export_dir.join("sheet.png"))?;
    let canon_png = canonical_png(&raw_png)?;
    Ok((canonical_json_bytes(atlas), canon_png, false))
}

fn try_atlas_cache<F>(
    fs: &F,
    previous: &Path,
    spec: AtlasSpec<'_>,
    settings: &Value,
) -> Option<(Vec<u8>, Vec<u8>)>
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
    let atlas_sha = manifest
        .get("entries")?
        .get(spec.id)?
        .get("sha256")?
        .as_str()?;
    let image_sha = manifest
        .get("entries")?
        .get(spec.image_id)?
        .get("sha256")?
        .as_str()?;
    if sha256_hex(&atlas_bytes) == atlas_sha && sha256_hex(&image_bytes) == image_sha {
        Some((atlas_bytes, image_bytes))
    } else {
        None
    }
}

pub(super) fn published_directory<F>(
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

pub(super) fn publish<F>(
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

pub(super) fn manifest_entry(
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::boot::memory::MemoryAssetFs;

    #[test]
    fn cache_uses_both_asset_ids_from_the_title_manifest() {
        let fs = MemoryAssetFs::new();
        let previous = Path::new("published");
        let spec = AtlasSpec {
            id: "moth-atlas",
            image_id: "moth-sprites",
            scale: 2,
        };
        let settings = json!({"scale": 2, "cooker": "moth-v1"});
        let atlas = b"moth atlas";
        let image = b"moth sprites";
        let mut manifest = AssetManifest::new();
        manifest.entries.insert(
            AssetId::new(spec.id).unwrap(),
            manifest_entry("atlas", ATLAS_PATH, atlas, &[spec.image_id], &[]),
        );
        manifest.entries.insert(
            AssetId::new(spec.image_id).unwrap(),
            manifest_entry("image", IMAGE_PATH, image, &[], &[]),
        );
        fs.seed(
            previous.join("cook-state.json"),
            canonical_json_bytes(&json!({"atlas": settings})),
        );
        fs.seed(
            previous.join("manifest.json"),
            manifest.canonical_bytes().unwrap(),
        );
        fs.seed(previous.join(ATLAS_PATH), atlas.to_vec());
        fs.seed(previous.join(IMAGE_PATH), image.to_vec());
        assert_eq!(
            try_atlas_cache(&fs, previous, spec, &settings),
            Some((atlas.to_vec(), image.to_vec()))
        );
        let other = AtlasSpec {
            image_id: "other-image",
            ..spec
        };
        assert!(try_atlas_cache(&fs, previous, other, &settings).is_none());
        fs.seed(previous.join(IMAGE_PATH), b"altered".to_vec());
        assert!(try_atlas_cache(&fs, previous, spec, &settings).is_none());
    }
}
