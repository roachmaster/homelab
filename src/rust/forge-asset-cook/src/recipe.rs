//! Sprite recipe parser, validator, and hierarchical part-pose solver (port of `recipe.py`).

use crate::error::CookError;
use crate::json_strict::parse_unique_json;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};

pub const STAGES: [&str; 3] = ["greybox", "flat", "final"];

/// Logical canvas dimensions and anchor pivot.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Canvas {
    pub width: i32,
    pub height: i32,
    pub pivot: [i32; 2],
}

/// One articulated character part.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Part {
    pub offset: [i32; 2],
    pub parent: Option<String>,
}

/// One drawing primitive inside a sprite layer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DrawOp {
    Pixel {
        color: String,
        at: [i32; 2],
    },
    Rect {
        color: String,
        at: [i32; 2],
        size: [i32; 2],
    },
    Line {
        color: String,
        from: [i32; 2],
        to: [i32; 2],
    },
    Polygon {
        color: String,
        points: Vec<[i32; 2]>,
    },
}

impl DrawOp {
    pub fn color(&self) -> &str {
        match self {
            Self::Pixel { color, .. }
            | Self::Rect { color, .. }
            | Self::Line { color, .. }
            | Self::Polygon { color, .. } => color,
        }
    }

    pub fn to_json_value(&self) -> Value {
        let mut obj = Map::new();
        match self {
            Self::Pixel { color, at } => {
                obj.insert("op".into(), Value::String("pixel".into()));
                obj.insert("color".into(), Value::String(color.clone()));
                obj.insert("at".into(), serde_json::json!(at));
            }
            Self::Rect { color, at, size } => {
                obj.insert("op".into(), Value::String("rect".into()));
                obj.insert("color".into(), Value::String(color.clone()));
                obj.insert("at".into(), serde_json::json!(at));
                obj.insert("size".into(), serde_json::json!(size));
            }
            Self::Line { color, from, to } => {
                obj.insert("op".into(), Value::String("line".into()));
                obj.insert("color".into(), Value::String(color.clone()));
                obj.insert("from".into(), serde_json::json!(from));
                obj.insert("to".into(), serde_json::json!(to));
            }
            Self::Polygon { color, points } => {
                obj.insert("op".into(), Value::String("polygon".into()));
                obj.insert("color".into(), Value::String(color.clone()));
                obj.insert("points".into(), serde_json::json!(points));
            }
        }
        Value::Object(obj)
    }
}

/// One ordered drawing layer belonging to a part/stage and optional skin/view.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Layer {
    pub name: String,
    pub stage: String,
    pub part: String,
    pub skin: Option<String>,
    pub view: Option<String>,
    pub draw: Vec<DrawOp>,
}

/// One part-local frame hitbox.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hitbox {
    pub part: String,
    pub at: [i32; 2],
    pub size: [i32; 2],
}

/// One animation frame inside a clip.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    pub duration_ms: i32,
    pub view: Option<String>,
    pub flip_x: bool,
    pub offsets: BTreeMap<String, [i32; 2]>,
    pub rotations: BTreeMap<String, i32>,
    pub hitboxes: BTreeMap<String, Hitbox>,
}

/// Validated sprite recipe retaining declaration order for clips.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Recipe {
    pub version: i32,
    pub canvas: Canvas,
    pub palette: BTreeMap<String, String>,
    pub parts: BTreeMap<String, Part>,
    pub layers: Vec<Layer>,
    pub clips: Vec<(String, Vec<Frame>)>,
}

impl Recipe {
    pub fn clip(&self, name: &str) -> Option<&[Frame]> {
        self.clips
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_slice())
    }

    pub fn has_clip(&self, name: &str) -> bool {
        self.clips.iter().any(|(k, _)| k == name)
    }

    pub fn total_frames(&self) -> usize {
        self.clips.iter().map(|(_, frames)| frames.len()).sum()
    }
}

/// World-space pose of a resolved character part.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PartPose {
    pub x: f64,
    pub y: f64,
    pub angle: i32,
    pub flip_x: bool,
}

/// Exact cos/sin matching `recipe.py:rotation`.
pub fn rotation(angle: i32) -> (f64, f64) {
    let norm = angle.rem_euclid(360);
    if norm % 90 == 0 {
        match norm / 90 {
            0 => (1.0, 0.0),
            1 => (0.0, 1.0),
            2 => (-1.0, 0.0),
            _ => (0.0, -1.0),
        }
    } else {
        let rad = (norm as f64).to_radians();
        (rad.cos(), rad.sin())
    }
}

impl PartPose {
    pub fn point(&self, x: f64, y: f64) -> (f64, f64) {
        let (cosine, sine) = rotation(self.angle);
        let rotated_x = x * cosine - y * sine;
        let wx = self.x + if self.flip_x { -rotated_x } else { rotated_x };
        let wy = self.y + x * sine + y * cosine;
        (wx, wy)
    }

    pub fn local_point(&self, x: f64, y: f64) -> (f64, f64) {
        let (cosine, sine) = rotation(self.angle);
        let mut dx = x - self.x;
        let dy = y - self.y;
        if self.flip_x {
            dx = -dx;
        }
        (dx * cosine + dy * sine, -dx * sine + dy * cosine)
    }

    pub fn bounds(&self, x: i32, y: i32, width: i32, height: i32) -> [i32; 4] {
        let xs = [x as f64 - 0.5, (x + width) as f64 - 0.5];
        let ys = [y as f64 - 0.5, (y + height) as f64 - 0.5];
        let mut min_x = f64::INFINITY;
        let mut max_x = f64::NEG_INFINITY;
        let mut min_y = f64::INFINITY;
        let mut max_y = f64::NEG_INFINITY;
        for &px in &xs {
            for &py in &ys {
                let (wx, wy) = self.point(px, py);
                min_x = min_x.min(wx);
                max_x = max_x.max(wx);
                min_y = min_y.min(wy);
                max_y = max_y.max(wy);
            }
        }
        let left = min_x.ceil() as i32;
        let top = min_y.ceil() as i32;
        let right = max_x.floor() as i32;
        let bottom = max_y.floor() as i32;
        [left, top, right - left + 1, bottom - top + 1]
    }
}

/// Round half to even, matching Python `round(float)`.
fn round_half_even(value: f64) -> f64 {
    value.round_ties_even()
}

pub(crate) fn is_identifier(s: &str) -> bool {
    let bytes = s.as_bytes();
    if bytes.is_empty() || bytes.len() > 64 || !bytes[0].is_ascii_alphabetic() {
        return false;
    }
    bytes[1..]
        .iter()
        .all(|&b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn check_identifier(s: &str, context: &str) -> Result<(), CookError> {
    if !is_identifier(s) {
        return Err(CookError::Recipe(format!(
            "{context} must use IDs that start with a letter"
        )));
    }
    Ok(())
}

pub(crate) fn check_fields<'a>(
    value: &'a Value,
    context: &str,
    required: &[&str],
    optional: &[&str],
) -> Result<&'a Map<String, Value>, CookError> {
    let map = value
        .as_object()
        .ok_or_else(|| CookError::Recipe(format!("{context} must be an object")))?;
    let mut missing: Vec<&str> = required
        .iter()
        .copied()
        .filter(|k| !map.contains_key(*k))
        .collect();
    missing.sort_unstable();
    if !missing.is_empty() {
        return Err(CookError::Recipe(format!(
            "{context} is missing {}",
            missing.join(", ")
        )));
    }
    let mut unexpected: Vec<&str> = map
        .keys()
        .map(String::as_str)
        .filter(|k| !required.contains(k) && !optional.contains(k))
        .collect();
    unexpected.sort_unstable();
    if !unexpected.is_empty() {
        return Err(CookError::Recipe(format!(
            "{context} has unknown fields: {}",
            unexpected.join(", ")
        )));
    }
    Ok(map)
}

pub(crate) fn check_entries<'a>(
    value: &'a Value,
    context: &str,
    maximum: usize,
    allow_empty: bool,
) -> Result<&'a Map<String, Value>, CookError> {
    let map = value.as_object().ok_or_else(|| {
        CookError::Recipe(format!(
            "{context} must be an object with {}–{maximum} entries",
            if allow_empty { 0 } else { 1 }
        ))
    })?;
    if (map.is_empty() && !allow_empty) || map.len() > maximum {
        return Err(CookError::Recipe(format!(
            "{context} must be an object with {}–{maximum} entries",
            if allow_empty { 0 } else { 1 }
        )));
    }
    for name in map.keys() {
        check_identifier(name, context)?;
    }
    Ok(map)
}

pub(crate) fn check_integer(
    value: &Value,
    minimum: i64,
    maximum: i64,
    context: &str,
) -> Result<i32, CookError> {
    let n = value
        .as_i64()
        .filter(|_| !value.is_boolean())
        .ok_or_else(|| {
            CookError::Recipe(format!(
                "{context} must be an integer from {minimum} to {maximum}"
            ))
        })?;
    if n < minimum || n > maximum {
        return Err(CookError::Recipe(format!(
            "{context} must be an integer from {minimum} to {maximum}"
        )));
    }
    Ok(n as i32)
}

fn check_pair(
    value: &Value,
    context: &str,
    minimum: i64,
    maximum: i64,
) -> Result<[i32; 2], CookError> {
    let arr = value
        .as_array()
        .filter(|a| a.len() == 2)
        .ok_or_else(|| CookError::Recipe(format!("{context} must be a pair of integers")))?;
    Ok([
        check_integer(&arr[0], minimum, maximum, context)?,
        check_integer(&arr[1], minimum, maximum, context)?,
    ])
}

pub(crate) fn check_sequence<'a>(
    value: &'a Value,
    context: &str,
    minimum: usize,
    maximum: usize,
) -> Result<&'a [Value], CookError> {
    let arr = value
        .as_array()
        .filter(|a| a.len() >= minimum && a.len() <= maximum)
        .ok_or_else(|| {
            CookError::Recipe(format!("{context} must contain {minimum}–{maximum} items"))
        })?;
    Ok(arr.as_slice())
}

fn check_hex_color(value: &Value, context: &str) -> Result<String, CookError> {
    let s = value.as_str().ok_or_else(|| {
        CookError::Recipe(format!("{context} must be an RGB color such as #627292"))
    })?;
    let bytes = s.as_bytes();
    if bytes.len() != 7 || bytes[0] != b'#' || !bytes[1..].iter().all(u8::is_ascii_hexdigit) {
        return Err(CookError::Recipe(format!(
            "{context} must be an RGB color such as #627292"
        )));
    }
    Ok(s.to_string())
}

/// Parse and strictly validate a v1 sprite recipe JSON string (bounded to 4 MiB).
pub fn parse_recipe_json(raw: &str) -> Result<Recipe, CookError> {
    if raw.len() > 4 * 1024 * 1024 {
        return Err(CookError::Recipe("recipe exceeds 4 MiB".into()));
    }
    let root_val = parse_unique_json(raw)?;
    let root = check_fields(
        &root_val,
        "recipe",
        &["version", "canvas", "palette", "parts", "layers", "clips"],
        &[],
    )?;
    let version = check_integer(&root["version"], 1, 1, "version")?;

    let canvas_map = check_fields(
        &root["canvas"],
        "canvas",
        &["width", "height", "pivot"],
        &[],
    )?;
    let width = check_integer(&canvas_map["width"], 1, 128, "canvas.width")?;
    let height = check_integer(&canvas_map["height"], 1, 128, "canvas.height")?;
    let pivot = check_pair(&canvas_map["pivot"], "canvas.pivot", 0, 127)?;
    if !(pivot[0] < width && pivot[1] < height) {
        return Err(CookError::Recipe(
            "canvas.pivot must be inside the canvas".into(),
        ));
    }
    let canvas = Canvas {
        width,
        height,
        pivot,
    };

    let mut palette = BTreeMap::new();
    for (name, color_val) in check_entries(&root["palette"], "palette", 256, false)? {
        let color = check_hex_color(color_val, &format!("palette.{name}"))?;
        palette.insert(name.clone(), color);
    }

    let parts_raw = check_entries(&root["parts"], "parts", 64, false)?;
    let part_names: BTreeSet<&str> = parts_raw.keys().map(String::as_str).collect();
    let mut parts = BTreeMap::new();
    for (name, part_val) in parts_raw {
        let ctx = format!("parts.{name}");
        let pm = check_fields(part_val, &ctx, &["offset"], &["parent"])?;
        let offset = check_pair(&pm["offset"], &format!("{ctx}.offset"), -512, 512)?;
        let parent = if let Some(pv) = pm.get("parent") {
            let p = pv
                .as_str()
                .filter(|s| part_names.contains(*s))
                .ok_or_else(|| CookError::Recipe(format!("{ctx}.parent has unknown ID {pv}")))?;
            Some(p.to_string())
        } else {
            None
        };
        parts.insert(name.clone(), Part { offset, parent });
    }
    let empty_off = BTreeMap::new();
    let empty_rot = BTreeMap::new();
    let _ = part_poses(&parts, &empty_off, &empty_rot, None, true)?;

    let mut layer_names = BTreeSet::new();
    let mut views = BTreeSet::new();
    let mut layers = Vec::new();
    for (idx, layer_val) in check_sequence(&root["layers"], "layers", 1, 256)?
        .iter()
        .enumerate()
    {
        let ctx = format!("layers[{idx}]");
        let lm = check_fields(
            layer_val,
            &ctx,
            &["name", "stage", "part", "draw"],
            &["skin", "view"],
        )?;
        let name = lm["name"]
            .as_str()
            .filter(|s| !s.trim().is_empty() && s.len() <= 100 && !layer_names.contains(*s))
            .ok_or_else(|| {
                CookError::Recipe(format!(
                    "{ctx}.name must be nonempty and unique (up to 100 characters)"
                ))
            })?
            .to_string();
        layer_names.insert(name.clone());

        let stage = lm["stage"]
            .as_str()
            .filter(|s| matches!(*s, "greybox" | "flat" | "finish"))
            .ok_or_else(|| {
                CookError::Recipe(format!("{ctx}.stage has unknown ID {}", lm["stage"]))
            })?
            .to_string();
        let part = lm["part"]
            .as_str()
            .filter(|s| part_names.contains(*s))
            .ok_or_else(|| CookError::Recipe(format!("{ctx}.part has unknown ID {}", lm["part"])))?
            .to_string();

        let view = if let Some(vv) = lm.get("view") {
            let v = vv.as_str().ok_or_else(|| {
                CookError::Recipe(format!("{ctx}.view must use IDs that start with a letter"))
            })?;
            check_identifier(v, &format!("{ctx}.view"))?;
            views.insert(v.to_string());
            Some(v.to_string())
        } else {
            None
        };

        let skin = if let Some(sv) = lm.get("skin") {
            let s = sv.as_str().ok_or_else(|| {
                CookError::Recipe(format!("{ctx}.skin must use IDs that start with a letter"))
            })?;
            check_identifier(s, &format!("{ctx}.skin"))?;
            if stage == "greybox" {
                return Err(CookError::Recipe(format!(
                    "{ctx}.skin is available on flat and finish layers"
                )));
            }
            Some(s.to_string())
        } else {
            None
        };

        let mut draw = Vec::new();
        for (didx, op_val) in check_sequence(&lm["draw"], &format!("{ctx}.draw"), 1, 512)?
            .iter()
            .enumerate()
        {
            draw.push(parse_draw_op(
                op_val,
                &palette,
                &format!("{ctx}.draw[{didx}]"),
            )?);
        }

        layers.push(Layer {
            name,
            stage,
            part,
            skin,
            view,
            draw,
        });
    }

    // Preserve exact clip declaration order from the raw JSON by scanning `clips` object keys.
    // Note: serde_json default `Map` uses `BTreeMap` unless `preserve_order` is enabled;
    // extract original key order directly from the raw text when needed.
    let clips_raw = check_entries(&root["clips"], "clips", 64, false)?;
    let ordered_clip_names =
        extract_clips_key_order(raw).unwrap_or_else(|| clips_raw.keys().cloned().collect());

    let mut total_frames = 0usize;
    let mut clips = Vec::with_capacity(clips_raw.len());
    for clip_name in ordered_clip_names {
        let frames_val = &clips_raw[&clip_name];
        let frames_slice = check_sequence(frames_val, &format!("clips.{clip_name}"), 1, 512)?;
        total_frames += frames_slice.len();
        let mut parsed_frames = Vec::with_capacity(frames_slice.len());
        for (fidx, fval) in frames_slice.iter().enumerate() {
            parsed_frames.push(parse_frame(
                fval,
                &part_names,
                &views,
                &format!("clips.{clip_name}[{fidx}]"),
            )?);
        }
        clips.push((clip_name, parsed_frames));
    }
    if total_frames > 512 {
        return Err(CookError::Recipe(
            "a recipe can contain up to 512 animation frames".into(),
        ));
    }

    Ok(Recipe {
        version,
        canvas,
        palette,
        parts,
        layers,
        clips,
    })
}

fn parse_draw_op(
    val: &Value,
    palette: &BTreeMap<String, String>,
    ctx: &str,
) -> Result<DrawOp, CookError> {
    let map = val
        .as_object()
        .ok_or_else(|| CookError::Recipe(format!("{ctx} must be a drawing operation")))?;
    let op = map
        .get("op")
        .and_then(Value::as_str)
        .ok_or_else(|| CookError::Recipe(format!("{ctx}.op has unknown ID")))?;
    let required: &[&str] = match op {
        "pixel" => &["op", "color", "at"],
        "rect" => &["op", "color", "at", "size"],
        "line" => &["op", "color", "from", "to"],
        "polygon" => &["op", "color", "points"],
        other => {
            return Err(CookError::Recipe(format!(
                "{ctx}.op has unknown ID '{other}'"
            )));
        }
    };
    let checked = check_fields(val, ctx, required, &[])?;
    let color = checked["color"]
        .as_str()
        .filter(|c| palette.contains_key(*c))
        .ok_or_else(|| {
            CookError::Recipe(format!("{ctx}.color has unknown ID {}", checked["color"]))
        })?
        .to_string();

    match op {
        "pixel" => Ok(DrawOp::Pixel {
            color,
            at: check_pair(&checked["at"], &format!("{ctx}.at"), -512, 512)?,
        }),
        "rect" => Ok(DrawOp::Rect {
            color,
            at: check_pair(&checked["at"], &format!("{ctx}.at"), -512, 512)?,
            size: check_pair(&checked["size"], &format!("{ctx}.size"), 1, 512)?,
        }),
        "line" => Ok(DrawOp::Line {
            color,
            from: check_pair(&checked["from"], &format!("{ctx}.from"), -512, 512)?,
            to: check_pair(&checked["to"], &format!("{ctx}.to"), -512, 512)?,
        }),
        "polygon" => {
            let pts_raw = check_sequence(&checked["points"], &format!("{ctx}.points"), 3, 64)?;
            let mut points = Vec::with_capacity(pts_raw.len());
            for pt in pts_raw {
                points.push(check_pair(pt, &format!("{ctx}.points"), -512, 512)?);
            }
            Ok(DrawOp::Polygon { color, points })
        }
        _ => unreachable!(),
    }
}

fn parse_frame(
    val: &Value,
    parts: &BTreeSet<&str>,
    views: &BTreeSet<String>,
    ctx: &str,
) -> Result<Frame, CookError> {
    let fm = check_fields(
        val,
        ctx,
        &["duration_ms"],
        &["offsets", "rotations", "view", "flip_x", "hitboxes"],
    )?;
    let duration_ms = check_integer(&fm["duration_ms"], 1, 60_000, &format!("{ctx}.duration_ms"))?;
    let view = if let Some(vv) = fm.get("view") {
        let v = vv
            .as_str()
            .filter(|s| views.contains(*s))
            .ok_or_else(|| CookError::Recipe(format!("{ctx}.view has unknown ID {vv}")))?;
        Some(v.to_string())
    } else {
        None
    };
    let flip_x = if let Some(fv) = fm.get("flip_x") {
        fv.as_bool()
            .ok_or_else(|| CookError::Recipe(format!("{ctx}.flip_x must be a boolean")))?
    } else {
        false
    };

    let mut offsets = BTreeMap::new();
    if let Some(ov) = fm.get("offsets") {
        for (part, delta) in check_entries(ov, &format!("{ctx}.offsets"), 64, true)? {
            if !parts.contains(part.as_str()) {
                return Err(CookError::Recipe(format!(
                    "{ctx}.offsets has unknown ID '{part}'"
                )));
            }
            offsets.insert(
                part.clone(),
                check_pair(delta, &format!("{ctx}.offsets.{part}"), -512, 512)?,
            );
        }
    }

    let mut rotations = BTreeMap::new();
    if let Some(rv) = fm.get("rotations") {
        for (part, ang) in check_entries(rv, &format!("{ctx}.rotations"), 64, true)? {
            if !parts.contains(part.as_str()) {
                return Err(CookError::Recipe(format!(
                    "{ctx}.rotations has unknown ID '{part}'"
                )));
            }
            rotations.insert(
                part.clone(),
                check_integer(ang, -180, 180, &format!("{ctx}.rotations.{part}"))?,
            );
        }
    }

    let mut hitboxes = BTreeMap::new();
    if let Some(hv) = fm.get("hitboxes") {
        for (name, box_val) in check_entries(hv, &format!("{ctx}.hitboxes"), 64, true)? {
            let bctx = format!("{ctx}.hitboxes.{name}");
            let bm = check_fields(box_val, &bctx, &["part", "at", "size"], &[])?;
            let part = bm["part"]
                .as_str()
                .filter(|s| parts.contains(*s))
                .ok_or_else(|| {
                    CookError::Recipe(format!("{bctx}.part has unknown ID {}", bm["part"]))
                })?
                .to_string();
            let at = check_pair(&bm["at"], &format!("{bctx}.at"), -512, 512)?;
            let size = check_pair(&bm["size"], &format!("{bctx}.size"), 1, 512)?;
            hitboxes.insert(name.clone(), Hitbox { part, at, size });
        }
    }

    Ok(Frame {
        duration_ms,
        view,
        flip_x,
        offsets,
        rotations,
        hitboxes,
    })
}

/// Resolve hierarchical world poses for every part (matches `recipe.py:part_poses`).
pub fn part_poses(
    parts: &BTreeMap<String, Part>,
    offsets: &BTreeMap<String, [i32; 2]>,
    rotations: &BTreeMap<String, i32>,
    mirror_axis: Option<i32>,
    snap: bool,
) -> Result<BTreeMap<String, PartPose>, CookError> {
    fn resolve(
        name: &str,
        parts: &BTreeMap<String, Part>,
        offsets: &BTreeMap<String, [i32; 2]>,
        rotations: &BTreeMap<String, i32>,
        poses: &mut BTreeMap<String, PartPose>,
        visiting: &mut BTreeSet<String>,
    ) -> Result<PartPose, CookError> {
        if let Some(&pose) = poses.get(name) {
            return Ok(pose);
        }
        if !visiting.insert(name.to_string()) {
            return Err(CookError::Recipe(format!("part parent cycle at '{name}'")));
        }
        let part = &parts[name];
        let parent = if let Some(parent_name) = &part.parent {
            resolve(parent_name, parts, offsets, rotations, poses, visiting)?
        } else {
            PartPose {
                x: 0.0,
                y: 0.0,
                angle: 0,
                flip_x: false,
            }
        };
        let [ox, oy] = part.offset;
        let [dx, dy] = offsets.get(name).copied().unwrap_or([0, 0]);
        let (wx, wy) = parent.point((ox + dx) as f64, (oy + dy) as f64);
        let rot = rotations.get(name).copied().unwrap_or(0);
        let pose = PartPose {
            x: wx,
            y: wy,
            angle: (parent.angle + rot).rem_euclid(360),
            flip_x: false,
        };
        visiting.remove(name);
        poses.insert(name.to_string(), pose);
        Ok(pose)
    }

    let mut poses = BTreeMap::new();
    let mut visiting = BTreeSet::new();
    for name in parts.keys() {
        resolve(name, parts, offsets, rotations, &mut poses, &mut visiting)?;
    }

    let mut out = BTreeMap::new();
    for (name, pose) in poses {
        let (x, y) = if snap {
            (round_half_even(pose.x), round_half_even(pose.y))
        } else {
            (pose.x, pose.y)
        };
        let final_x = match mirror_axis {
            Some(axis) => 2.0 * (axis as f64) - x,
            None => x,
        };
        out.insert(
            name,
            PartPose {
                x: final_x,
                y,
                angle: pose.angle,
                flip_x: mirror_axis.is_some(),
            },
        );
    }
    Ok(out)
}

/// Resolve all part poses for one animation frame.
pub fn frame_poses(
    recipe: &Recipe,
    frame: &Frame,
    snap: bool,
) -> Result<BTreeMap<String, PartPose>, CookError> {
    let mirror = frame.flip_x.then_some(recipe.canvas.pivot[0]);
    part_poses(
        &recipe.parts,
        &frame.offsets,
        &frame.rotations,
        mirror,
        snap,
    )
}

/// Compute world-space `[x, y, w, h]` hitboxes for a frame.
pub fn frame_hitboxes(
    frame: &Frame,
    poses: &BTreeMap<String, PartPose>,
) -> BTreeMap<String, [i32; 4]> {
    let mut out = BTreeMap::new();
    for (name, h) in &frame.hitboxes {
        let pose = poses[&h.part];
        out.insert(
            name.clone(),
            pose.bounds(h.at[0], h.at[1], h.size[0], h.size[1]),
        );
    }
    out
}

/// Select visible layers for `(stage, skin, view)` in authored order.
pub fn visible_layers<'a>(
    recipe: &'a Recipe,
    stage: &str,
    skin: Option<&str>,
    view: Option<&str>,
) -> Result<Vec<&'a Layer>, CookError> {
    if let Some(sk) = skin {
        if !recipe.layers.iter().any(|l| l.skin.as_deref() == Some(sk)) {
            return Err(CookError::Recipe(format!("unknown skin '{sk}'")));
        }
    }
    let layers: Vec<&Layer> = recipe
        .layers
        .iter()
        .filter(|l| {
            let stage_ok = if stage == "final" {
                l.stage == "flat" || l.stage == "finish"
            } else {
                l.stage == stage
            };
            let skin_ok = l.skin.is_none() || l.skin.as_deref() == skin;
            let view_ok = l.view.as_deref() == view;
            stage_ok && skin_ok && view_ok
        })
        .collect();
    let required_stage = if stage == "final" { "flat" } else { stage };
    if !layers.iter().any(|l| l.stage == required_stage) {
        return Err(CookError::Recipe(format!(
            "add a visible {required_stage} layer for {}",
            view.unwrap_or("the default view")
        )));
    }
    Ok(layers)
}

/// Preserve top-level `"clips"` object key order from raw JSON text (so atlas packing
/// order matches Python's insertion-ordered dict 100%).
fn extract_clips_key_order(raw: &str) -> Option<Vec<String>> {
    let bytes = raw.as_bytes();
    let mut i = 0;
    let mut depth: usize = 0;
    let mut in_clips = false;
    let mut clips_depth: usize = 0;
    let mut keys = Vec::new();
    let mut expect_key_at_top = false;
    let mut last_top_key = String::new();

    while i < bytes.len() {
        match bytes[i] {
            b'"' => {
                let (s, next) = parse_json_str(raw, i)?;
                i = next;
                let mut j = i;
                while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                    j += 1;
                }
                if j < bytes.len() && bytes[j] == b':' {
                    if depth == 1 && expect_key_at_top {
                        last_top_key = s;
                        expect_key_at_top = false;
                    } else if in_clips && depth == clips_depth {
                        keys.push(s);
                    }
                }
            }
            b'{' => {
                depth += 1;
                if depth == 1 {
                    expect_key_at_top = true;
                } else if depth == 2 && last_top_key == "clips" && !in_clips {
                    in_clips = true;
                    clips_depth = depth;
                }
                i += 1;
            }
            b'}' => {
                if in_clips && depth == clips_depth {
                    return Some(keys);
                }
                depth = depth.saturating_sub(1);
                i += 1;
            }
            b',' => {
                if depth == 1 {
                    expect_key_at_top = true;
                }
                i += 1;
            }
            _ => i += 1,
        }
    }
    None
}

fn parse_json_str(raw: &str, start: usize) -> Option<(String, usize)> {
    let bytes = raw.as_bytes();
    let mut i = start + 1;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            i += 2;
        } else if bytes[i] == b'"' {
            let slice = &raw[start..=i];
            let s: String = serde_json::from_str(slice).ok()?;
            return Some((s, i + 1));
        } else {
            i += 1;
        }
    }
    None
}
