//! Game asset cooker (`cook.py`) and Scout character showcase exporter (`build_assets.py`).

use crate::error::CookError;
use crate::illustrated::{export_illustrated, load_skin, paint_frame, render_sheet, XmlElem};
use crate::json_strict::sha256_hex;
use crate::png::parse_png_dimensions;
use crate::ports::{AssetFsRequest, AssetFsResponse, RasterProcRequest, RasterProcResponse};
use crate::raster::{rgba_palette, Raster};
use crate::recipe::{
    frame_hitboxes, frame_poses, parse_recipe_json, visible_layers, Frame, Recipe,
};
use forge_core::io_client::IoClient;
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use super::fs_ops::{create_temp_dir, read_bytes, resolve_exe};
use super::types::{
    gif_delays, CharacterShowcaseOptions, CharacterShowcaseReport, SHOWCASE_BG, SHOWCASE_VIEWS,
};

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
