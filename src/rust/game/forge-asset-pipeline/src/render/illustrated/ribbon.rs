//! Render the frames of a named animation as one horizontal strip.
use super::{load_skin, paint_frame, render_sheet, XmlElem};
use crate::error::CookError;
use crate::ports::{AssetFsRequest, AssetFsResponse, RasterProcRequest, RasterProcResponse};
use crate::recipe::{frame_poses, Frame, Recipe};
use forge_core::io_client::IoClient;
use std::collections::BTreeSet;
use std::path::Path;

#[allow(clippy::too_many_arguments)]
pub fn export_clip_ribbon<F, P>(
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
    sheet.serialize(&mut svg);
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
