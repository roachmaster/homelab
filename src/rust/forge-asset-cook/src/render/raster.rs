//! Pure-Rust RGBA software rasterizer and sprite/step atlas exporter (port of `pixel_art.py`).

use crate::error::CookError;
use crate::png::encode_rgba_png;
use crate::recipe::{frame_hitboxes, frame_poses, visible_layers, DrawOp, PartPose, Recipe};
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;

/// Tightly packed RGBA software framebuffer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Raster {
    pub width: i32,
    pub height: i32,
    pub pixels: Vec<u8>,
}

impl Raster {
    pub fn new(width: i32, height: i32) -> Self {
        let len = (width.max(0) as usize) * (height.max(0) as usize) * 4;
        Self {
            width,
            height,
            pixels: vec![0u8; len],
        }
    }

    pub fn rect(&mut self, x: i32, y: i32, width: i32, height: i32, color: [u8; 4]) {
        let left = x.max(0);
        let right = (x + width).min(self.width);
        if left >= right {
            return;
        }
        let top = y.max(0);
        let bottom = (y + height).min(self.height);
        for py in top..bottom {
            for px in left..right {
                let idx = ((py * self.width + px) as usize) * 4;
                self.pixels[idx..idx + 4].copy_from_slice(&color);
            }
        }
    }

    pub fn line(&mut self, a: [i32; 2], b: [i32; 2], color: [u8; 4]) {
        let mut x = a[0];
        let mut y = a[1];
        let end_x = b[0];
        let end_y = b[1];
        let dx = (end_x - x).abs();
        let dy = -(end_y - y).abs();
        let step_x = if x < end_x { 1 } else { -1 };
        let step_y = if y < end_y { 1 } else { -1 };
        let mut error = dx + dy;
        loop {
            self.rect(x, y, 1, 1, color);
            if x == end_x && y == end_y {
                break;
            }
            let twice = 2 * error;
            if twice >= dy {
                error += dy;
                x += step_x;
            }
            if twice <= dx {
                error += dx;
                y += step_y;
            }
        }
    }

    pub fn polygon(&mut self, points: &[[i32; 2]], color: [u8; 4]) {
        if points.len() < 3 {
            return;
        }
        let min_y = points.iter().map(|p| p[1]).min().unwrap_or(0).max(0);
        let max_y = points
            .iter()
            .map(|p| p[1])
            .max()
            .unwrap_or(0)
            .min(self.height - 1);

        for y in min_y..=max_y {
            let mut crossings: Vec<Rational> = Vec::new();
            for idx in 0..points.len() {
                let p1 = points[idx];
                let p2 = points[(idx + 1) % points.len()];
                let y_lo = p1[1].min(p2[1]);
                let y_hi = p1[1].max(p2[1]);
                if y_lo <= y && y < y_hi {
                    // Exact rational: x1 + (y - y1) * (x2 - x1) / (y2 - y1)
                    let num = i128::from(p1[0]) * i128::from(p2[1] - p1[1])
                        + i128::from(y - p1[1]) * i128::from(p2[0] - p1[0]);
                    let den = i128::from(p2[1] - p1[1]);
                    crossings.push(Rational::new(num, den));
                }
            }
            crossings.sort();
            for pair in crossings.chunks_exact(2) {
                let first = pair[0].ceil_i32();
                let last = pair[1].floor_i32();
                if first <= last {
                    self.rect(first, y, last - first + 1, 1, color);
                }
            }
        }
        for idx in 0..points.len() {
            self.line(points[idx], points[(idx + 1) % points.len()], color);
        }
    }

    pub fn draw(&mut self, op: &DrawOp, pose: PartPose, palette: &BTreeMap<String, [u8; 4]>) {
        let color = palette[op.color()];
        if pose.angle == 0 && !pose.flip_x {
            self.draw_untransformed(op, [pose.x as i32, pose.y as i32], color);
            return;
        }

        let [x, y, width, height] = operation_bounds(op);
        let [bl, bt, span_x, span_y] = pose.bounds(x, y, width, height);
        let right = self.width.min(bl + span_x);
        let bottom = self.height.min(bt + span_y);
        let left = bl.max(0);
        let top = bt.max(0);
        if left >= right || top >= bottom {
            return;
        }

        let mut mask = Raster::new(width, height);
        mask.draw_untransformed(op, [-x, -y], color);
        for py in top..bottom {
            for px in left..right {
                let (lx, ly) = pose.local_point(px as f64, py as f64);
                let sx = (lx + 0.5).floor() as i32 - x;
                let sy = (ly + 0.5).floor() as i32 - y;
                if (0..width).contains(&sx) && (0..height).contains(&sy) {
                    let alpha_idx = ((sy * width + sx) as usize) * 4 + 3;
                    if mask.pixels[alpha_idx] != 0 {
                        self.rect(px, py, 1, 1, color);
                    }
                }
            }
        }
    }

    pub fn draw_untransformed(&mut self, op: &DrawOp, origin: [i32; 2], color: [u8; 4]) {
        match op {
            DrawOp::Pixel { at, .. } => {
                let [x, y] = translated(*at, origin);
                self.rect(x, y, 1, 1, color);
            }
            DrawOp::Rect { at, size, .. } => {
                let [x, y] = translated(*at, origin);
                self.rect(x, y, size[0], size[1], color);
            }
            DrawOp::Line { from, to, .. } => {
                self.line(translated(*from, origin), translated(*to, origin), color);
            }
            DrawOp::Polygon { points, .. } => {
                let pts: Vec<[i32; 2]> = points.iter().map(|p| translated(*p, origin)).collect();
                self.polygon(&pts, color);
            }
        }
    }

    pub fn copy_into(&self, destination: &mut Raster, x: i32, y: i32) {
        let row_bytes = (self.width as usize) * 4;
        for row in 0..(self.height as usize) {
            let src_start = row * row_bytes;
            let dst_start =
                (((y as usize) + row) * (destination.width as usize) + (x as usize)) * 4;
            destination.pixels[dst_start..dst_start + row_bytes]
                .copy_from_slice(&self.pixels[src_start..src_start + row_bytes]);
        }
    }

    pub fn encode_png(&self) -> Result<Vec<u8>, CookError> {
        encode_rgba_png(self.width as u32, self.height as u32, &self.pixels)
    }
}

/// Grid-packed sprite atlas.
#[derive(Clone, Debug)]
pub struct Atlas {
    pub width: i32,
    pub height: i32,
    pub columns: usize,
    pub index: usize,
    pub sheet: Raster,
}

impl Atlas {
    pub fn new(width: i32, height: i32, count: usize) -> Self {
        let columns = count.clamp(1, 8);
        let rows = count.div_ceil(columns).max(1);
        Self {
            width,
            height,
            columns,
            index: 0,
            sheet: Raster::new(width * columns as i32, height * rows as i32),
        }
    }

    pub fn add(&mut self, image: &Raster) -> [i32; 4] {
        let row = (self.index / self.columns) as i32;
        let col = (self.index % self.columns) as i32;
        let x = col * self.width;
        let y = row * self.height;
        image.copy_into(&mut self.sheet, x, y);
        self.index += 1;
        [x, y, self.width, self.height]
    }
}

fn translated(point: [i32; 2], origin: [i32; 2]) -> [i32; 2] {
    [point[0] + origin[0], point[1] + origin[1]]
}

fn operation_bounds(op: &DrawOp) -> [i32; 4] {
    match op {
        DrawOp::Pixel { at, .. } => [at[0], at[1], 1, 1],
        DrawOp::Rect { at, size, .. } => [at[0], at[1], size[0], size[1]],
        DrawOp::Line { from, to, .. } => {
            let min_x = from[0].min(to[0]);
            let max_x = from[0].max(to[0]);
            let min_y = from[1].min(to[1]);
            let max_y = from[1].max(to[1]);
            [min_x, min_y, max_x - min_x + 1, max_y - min_y + 1]
        }
        DrawOp::Polygon { points, .. } => {
            let min_x = points.iter().map(|p| p[0]).min().unwrap_or(0);
            let max_x = points.iter().map(|p| p[0]).max().unwrap_or(0);
            let min_y = points.iter().map(|p| p[1]).min().unwrap_or(0);
            let max_y = points.iter().map(|p| p[1]).max().unwrap_or(0);
            [min_x, min_y, max_x - min_x + 1, max_y - min_y + 1]
        }
    }
}

pub fn rgba_palette(recipe: &Recipe) -> BTreeMap<String, [u8; 4]> {
    let mut out = BTreeMap::new();
    for (name, hex) in &recipe.palette {
        let r = u8::from_str_radix(&hex[1..3], 16).unwrap_or(0);
        let g = u8::from_str_radix(&hex[3..5], 16).unwrap_or(0);
        let b = u8::from_str_radix(&hex[5..7], 16).unwrap_or(0);
        out.insert(name.clone(), [r, g, b, 255]);
    }
    out
}

/// Output of `export_sprites`: encoded PNG bytes plus manifest JSON value.
#[derive(Clone, Debug)]
pub struct SpriteExport {
    pub png: Vec<u8>,
    pub manifest: Value,
    pub sheet: Raster,
}

/// Output of `export_steps`: encoded PNG bytes plus steps JSON value.
#[derive(Clone, Debug)]
pub struct StepsExport {
    pub png: Vec<u8>,
    pub manifest: Value,
    pub sheet: Raster,
}

/// Pure sprite-sheet export matching `pixel_art.py:export_sprites`.
pub fn export_sprites(
    recipe: &Recipe,
    stage: &str,
    skin: Option<&str>,
) -> Result<SpriteExport, CookError> {
    let mut views_needed: Vec<Option<&str>> = Vec::new();
    for (_, frames) in &recipe.clips {
        for frame in frames {
            let v = frame.view.as_deref();
            if !views_needed.contains(&v) {
                views_needed.push(v);
            }
        }
    }
    let mut layers_by_view = BTreeMap::new();
    for v in views_needed {
        let layers = visible_layers(recipe, stage, skin, v)?;
        layers_by_view.insert(v.map(str::to_string), layers);
    }

    let width = recipe.canvas.width;
    let height = recipe.canvas.height;
    let palette = rgba_palette(recipe);
    let mut atlas = Atlas::new(width, height, recipe.total_frames());
    let mut clips_obj = Map::new();

    for (clip_name, frames) in &recipe.clips {
        let mut frame_list = Vec::with_capacity(frames.len());
        for frame in frames {
            let poses = frame_poses(recipe, frame, true)?;
            let mut image = Raster::new(width, height);
            for layer in &layers_by_view[&frame.view] {
                for op in &layer.draw {
                    image.draw(op, poses[&layer.part], &palette);
                }
            }
            let rect = atlas.add(&image);
            let hitboxes = frame_hitboxes(frame, &poses);
            frame_list.push(json!({
                "rect": rect,
                "duration_ms": frame.duration_ms,
                "hitboxes": hitboxes,
            }));
        }
        clips_obj.insert(clip_name.clone(), Value::Array(frame_list));
    }

    let manifest = json!({
        "version": 1,
        "image": "sheet.png",
        "stage": stage,
        "skin": skin,
        "frame_size": [width, height],
        "pivot": recipe.canvas.pivot,
        "clips": clips_obj,
    });
    let png = atlas.sheet.encode_png()?;
    Ok(SpriteExport {
        png,
        manifest,
        sheet: atlas.sheet,
    })
}

/// Pure cumulative step-sheet export matching `pixel_art.py:export_steps`.
pub fn export_steps(
    recipe: &Recipe,
    stage: &str,
    skin: Option<&str>,
    clip: &str,
    frame_idx: usize,
    layer_filter: Option<&str>,
) -> Result<StepsExport, CookError> {
    let frames = recipe
        .clip(clip)
        .ok_or_else(|| CookError::Recipe(format!("unknown clip '{clip}'")))?;
    if frame_idx >= frames.len() {
        return Err(CookError::Recipe(format!(
            "frame for '{clip}' must be between 0 and {}",
            frames.len() - 1
        )));
    }
    let frame = &frames[frame_idx];
    let layers = visible_layers(recipe, stage, skin, frame.view.as_deref())?;
    if let Some(lf) = layer_filter {
        if !layers.iter().any(|l| l.name == lf) {
            return Err(CookError::Recipe(format!(
                "layer '{lf}' is unavailable in the selected stage and skin"
            )));
        }
    }

    let count: usize = layers
        .iter()
        .filter(|l| layer_filter.is_none() || layer_filter == Some(l.name.as_str()))
        .map(|l| l.draw.len())
        .sum();
    if count > 512 {
        return Err(CookError::Recipe(
            "a step sheet can contain up to 512 operations; use --layer for a smaller view".into(),
        ));
    }

    let width = recipe.canvas.width;
    let height = recipe.canvas.height;
    let palette = rgba_palette(recipe);
    let poses = frame_poses(recipe, frame, true)?;
    let mut atlas = Atlas::new(width, height, count);
    let mut image = Raster::new(width, height);
    let mut steps = Vec::with_capacity(count);

    for layer in &layers {
        for op in &layer.draw {
            image.draw(op, poses[&layer.part], &palette);
            if layer_filter.is_none() || layer_filter == Some(layer.name.as_str()) {
                let rect = atlas.add(&image);
                steps.push(json!({
                    "rect": rect,
                    "layer": layer.name,
                    "part": layer.part,
                    "draw": op.to_json_value(),
                }));
            }
        }
        if layer_filter == Some(layer.name.as_str()) {
            break;
        }
    }

    let manifest = json!({
        "version": 1,
        "image": "steps.png",
        "clip": clip,
        "frame": frame_idx,
        "stage": stage,
        "skin": skin,
        "steps": steps,
    });
    let png = atlas.sheet.encode_png()?;
    Ok(StepsExport {
        png,
        manifest,
        sheet: atlas.sheet,
    })
}

/// Exact rational number (`den > 0`) for Python `Fraction` scanline parity.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Rational {
    num: i128,
    den: i128,
}

impl Rational {
    fn new(mut num: i128, mut den: i128) -> Self {
        if den < 0 {
            num = -num;
            den = -den;
        }
        Self { num, den }
    }

    fn ceil_i32(self) -> i32 {
        if self.num >= 0 {
            ((self.num + self.den - 1) / self.den) as i32
        } else {
            (self.num / self.den) as i32
        }
    }

    fn floor_i32(self) -> i32 {
        if self.num >= 0 {
            (self.num / self.den) as i32
        } else {
            ((self.num - self.den + 1) / self.den) as i32
        }
    }
}

impl Ord for Rational {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        (self.num * other.den).cmp(&(other.num * self.den))
    }
}

impl PartialOrd for Rational {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}
