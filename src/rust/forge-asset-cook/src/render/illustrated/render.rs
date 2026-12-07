//! Part-local SVG artwork composition and supersampled 4x atlas export (port of `illustrated.py`).

use crate::error::CookError;
use crate::png::parse_png_dimensions;
use crate::ports::{AssetFsRequest, AssetFsResponse, RasterProcRequest, RasterProcResponse};
use crate::recipe::{frame_hitboxes, frame_poses, Recipe};
use forge_core::io_client::IoClient;
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use super::art::*;
use super::xml::*;

/// Compose the supersampled illustrated SVG atlas and v2 manifest (no subprocess calls).
pub fn build_illustrated_sheet_svg<F>(
    fs: &F,
    recipe: &Recipe,
    skin_path: &Path,
    scale: u32,
) -> Result<IllustratedSvgOutput, CookError>
where
    F: IoClient<Request = AssetFsRequest, Response = AssetFsResponse, Error = CookError>,
{
    if !(1..=8).contains(&scale) {
        return Err(CookError::Recipe(
            "--scale must be an integer from 1 to 8".into(),
        ));
    }
    let width = recipe.canvas.width as u32;
    let height = recipe.canvas.height as u32;
    let frame_count = recipe.total_frames() as u32;
    let columns = frame_count.clamp(1, 8);
    let rows = frame_count.div_ceil(columns).max(1);
    let logical_size = [width * columns, height * rows];
    let scaled_size = [logical_size[0] * scale, logical_size[1] * scale];
    let working_size = [scaled_size[0] * 2, scaled_size[1] * 2];
    if u64::from(working_size[0]) * u64::from(working_size[1]) > 64 * 1024 * 1024 {
        return Err(CookError::Recipe(
            "illustrated working atlas exceeds 64 megapixels; try a lower --scale".into(),
        ));
    }

    let mut defs_children = Vec::new();
    let loaded = load_skin(fs, skin_path, recipe, &mut defs_children)?;

    let mut sheet = XmlElem::new(
        "svg",
        vec![
            ("xmlns".into(), SVG_NS.into()),
            ("xmlns:xlink".into(), XLINK_NS.into()),
            ("width".into(), working_size[0].to_string()),
            ("height".into(), working_size[1].to_string()),
            (
                "viewBox".into(),
                format!("0 0 {} {}", logical_size[0], logical_size[1]),
            ),
        ],
    );
    let mut defs = XmlElem::new("defs", Vec::new());
    defs.children = defs_children;
    sheet.children.push(defs);

    let empty_set = BTreeSet::new();
    let mut clips_obj = Map::new();
    let mut index = 0u32;
    for (clip_name, frames) in &recipe.clips {
        let mut frame_list = Vec::with_capacity(frames.len());
        for (number, frame) in frames.iter().enumerate() {
            let row = index / columns;
            let col = index % columns;
            let x = col * width;
            let y = row * height;
            let view_name = frame.view.as_deref().unwrap_or("side");
            let view = loaded.views.get(view_name).ok_or_else(|| {
                CookError::Recipe(format!("illustrated skin is missing view '{view_name}'"))
            })?;
            let unsnapped = frame_poses(recipe, frame, false)?;
            let snapped = frame_poses(recipe, frame, true)?;
            let g = loaded
                .grips
                .get(&(clip_name.clone(), number))
                .unwrap_or(&empty_set);
            let h = loaded
                .hidden
                .get(&(clip_name.clone(), number))
                .unwrap_or(&empty_set);
            paint_frame(
                &mut sheet,
                (x as i32, y as i32),
                (width as i32, height as i32),
                view,
                &unsnapped,
                g,
                h,
            )?;
            frame_list.push(json!({
                "rect": [x * scale, y * scale, width * scale, height * scale],
                "duration_ms": frame.duration_ms,
                "hitboxes": frame_hitboxes(frame, &snapped),
            }));
            index += 1;
        }
        clips_obj.insert(clip_name.clone(), Value::Array(frame_list));
    }

    let manifest = json!({
        "version": 2,
        "image": "sheet.png",
        "atlas_scale": scale,
        "logical_frame_size": [width, height],
        "frame_size": [width * scale, height * scale],
        "pivot": recipe.canvas.pivot,
        "atlas_pivot": [recipe.canvas.pivot[0] * scale as i32, recipe.canvas.pivot[1] * scale as i32],
        "clips": clips_obj,
    });

    let mut svg = String::new();
    sheet.serialize(&mut svg);

    Ok(IllustratedSvgOutput {
        svg,
        logical_size,
        scaled_size,
        working_size,
        manifest,
    })
}

/// Rasterize an assembled SVG sheet via `gdk-pixbuf-thumbnailer` and ImageMagick (`magick`/`convert`).
pub(crate) fn render_sheet<F, P>(
    fs: &F,
    proc_client: &P,
    source_svg: &Path,
    working_png: &Path,
    output_png: &Path,
    working_size: [u32; 2],
    final_size: [u32; 2],
) -> Result<(), CookError>
where
    F: IoClient<Request = AssetFsRequest, Response = AssetFsResponse, Error = CookError>,
    P: IoClient<Request = RasterProcRequest, Response = RasterProcResponse, Error = CookError>,
{
    let thumbnailer = resolve_exe(fs, "gdk-pixbuf-thumbnailer")?;
    let convert = match resolve_exe(fs, "magick")? {
        Some(p) => Some(p),
        None => resolve_exe(fs, "convert")?,
    };
    let (Some(thumbnailer), Some(convert)) = (thumbnailer, convert) else {
        return Err(CookError::Process(
            "illustrated export requires gdk-pixbuf-thumbnailer and ImageMagick".into(),
        ));
    };

    let steps = [
        (
            thumbnailer.to_string_lossy().into_owned(),
            vec![
                "-s".to_string(),
                working_size[0].max(working_size[1]).to_string(),
                source_svg.to_string_lossy().into_owned(),
                working_png.to_string_lossy().into_owned(),
            ],
            working_png,
            working_size,
        ),
        (
            convert.to_string_lossy().into_owned(),
            vec![
                working_png.to_string_lossy().into_owned(),
                "-alpha".to_string(),
                "on".to_string(),
                "-filter".to_string(),
                "box".to_string(),
                "-resize".to_string(),
                format!("{}x{}!", final_size[0], final_size[1]),
                format!("PNG32:{}", output_png.display()),
            ],
            output_png,
            final_size,
        ),
    ];

    for (program, args, out_path, expected_dims) in steps {
        let res = proc_client.execute(RasterProcRequest {
            program: program.clone(),
            args,
            env_overrides: BTreeMap::new(),
        })?;
        let label = Path::new(&program)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(&program);
        if res.exit_code != 0 {
            return Err(CookError::Process(format!(
                "{label} failed: {}",
                res.stderr.trim()
            )));
        }
        let bytes = read_bytes(fs, out_path)?;
        let (w, h) = parse_png_dimensions(&bytes)
            .map_err(|_| CookError::Process(format!("{label} did not produce PNG art")))?;
        if [w, h] != expected_dims {
            return Err(CookError::Process(format!(
                "{label} produced unexpected atlas dimensions"
            )));
        }
    }
    Ok(())
}

/// Compose, rasterize, and atomically write an illustrated atlas + `manifest.json`.
pub fn export_illustrated<F, P>(
    fs: &F,
    proc_client: &P,
    recipe: &Recipe,
    skin_path: &Path,
    scale: u32,
    output_dir: &Path,
) -> Result<IllustratedManifest, CookError>
where
    F: IoClient<Request = AssetFsRequest, Response = AssetFsResponse, Error = CookError>,
    P: IoClient<Request = RasterProcRequest, Response = RasterProcResponse, Error = CookError>,
{
    let built = build_illustrated_sheet_svg(fs, recipe, skin_path, scale)?;
    fs.execute(AssetFsRequest::CreateDirAll(output_dir.to_path_buf()))?;
    for name in ["sheet.png", "manifest.json"] {
        let p = output_dir.join(name);
        if is_dir(fs, &p)? {
            return Err(CookError::Recipe(format!(
                "output path is a directory: {}",
                p.display()
            )));
        }
    }
    let temp = create_temp_dir(fs, output_dir, ".illustrated-")?;
    let outcome = (|| -> Result<IllustratedManifest, CookError> {
        let svg_path = temp.join("sheet.svg");
        let work_png = temp.join("supersampled.png");
        let out_png = temp.join("sheet.png");
        let out_manifest = temp.join("manifest.json");
        fs.execute(AssetFsRequest::WriteBytes {
            path: svg_path.clone(),
            bytes: built.svg.into_bytes(),
        })?;
        render_sheet(
            fs,
            proc_client,
            &svg_path,
            &work_png,
            &out_png,
            built.working_size,
            built.scaled_size,
        )?;
        let mut json_str = serde_json::to_string_pretty(&built.manifest)
            .map_err(|e| CookError::Recipe(e.to_string()))?;
        json_str.push('\n');
        fs.execute(AssetFsRequest::WriteBytes {
            path: out_manifest.clone(),
            bytes: json_str.into_bytes(),
        })?;
        fs.execute(AssetFsRequest::Rename {
            from: out_png,
            to: output_dir.join("sheet.png"),
        })?;
        fs.execute(AssetFsRequest::Rename {
            from: out_manifest,
            to: output_dir.join("manifest.json"),
        })?;
        Ok(IllustratedManifest {
            manifest: built.manifest,
        })
    })();
    let _ = fs.execute(AssetFsRequest::RemoveDirAll(temp));
    outcome
}
