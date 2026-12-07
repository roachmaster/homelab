//! Authored v1 level validator, default materializer, and Scout motion/collider contracts
//! (port of `level.py` and `cook.py` domain helpers).

use crate::error::CookError;
use crate::json_strict::parse_unique_json;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};

/// Required motion clips and exact frame counts for the Scout runtime contract.
pub const MOTION_FRAMES: [(&str, usize); 4] =
    [("idle", 1), ("walk", 4), ("jump", 12), ("crouch", 4)];

/// Surface friction/restitution table entry.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SurfaceData {
    pub id: String,
    pub friction_q16: i32,
    pub restitution_q16: i32,
}

/// Optional guard patrol segment.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PatrolData {
    pub first_x: i32,
    pub last_x: i32,
    pub period_ticks: i32,
}

/// Spawn entry inside a level.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpawnData {
    pub id: i32,
    pub kind: String,
    pub x: i32,
    pub y: i32,
    pub patrol: Option<PatrolData>,
}

/// Validated v1 authored level with deterministically sorted spawns and surfaces.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LevelData {
    pub version: i32,
    pub id: String,
    pub mode: String,
    pub width: i32,
    pub height: i32,
    pub tiles: Vec<String>,
    pub spawns: Vec<SpawnData>,
    pub atlas: String,
    pub surface: String,
    pub surfaces: Vec<SurfaceData>,
}

/// Foot-relative Q16 body collider derived from the Scout idle hitbox.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BodyCollider {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

pub fn is_asset_id(s: &str) -> bool {
    let b = s.as_bytes();
    if b.is_empty() || b.len() > 64 || !b[0].is_ascii_lowercase() {
        return false;
    }
    b[1..]
        .iter()
        .all(|&c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
}

fn check_asset_id(val: &Value, ctx: &str) -> Result<String, CookError> {
    let s = val
        .as_str()
        .filter(|s| is_asset_id(s))
        .ok_or_else(|| CookError::Level(format!("{ctx}: expected a lowercase asset ID")))?;
    Ok(s.to_string())
}

fn check_int(val: &Value, ctx: &str, min: i64, max: i64) -> Result<i32, CookError> {
    let n = val
        .as_i64()
        .filter(|_| !val.is_boolean())
        .ok_or_else(|| CookError::Level(format!("{ctx}: expected an integer in {min}..{max}")))?;
    if n < min || n > max {
        return Err(CookError::Level(format!(
            "{ctx}: expected an integer in {min}..{max}"
        )));
    }
    Ok(n as i32)
}

fn check_fields<'a>(
    val: &'a Value,
    ctx: &str,
    required: &[&str],
    optional: &[&str],
) -> Result<&'a Map<String, Value>, CookError> {
    let map = val
        .as_object()
        .ok_or_else(|| CookError::Level(format!("{ctx}: expected an object")))?;
    let mut missing: Vec<&str> = required
        .iter()
        .copied()
        .filter(|k| !map.contains_key(*k))
        .collect();
    missing.sort_unstable();
    if !missing.is_empty() {
        return Err(CookError::Level(format!(
            "{ctx}: missing {}",
            missing.join(", ")
        )));
    }
    let mut extra: Vec<&str> = map
        .keys()
        .map(String::as_str)
        .filter(|k| !required.contains(k) && !optional.contains(k))
        .collect();
    extra.sort_unstable();
    if !extra.is_empty() {
        return Err(CookError::Level(format!(
            "{ctx}: unknown fields {}",
            extra.join(", ")
        )));
    }
    Ok(map)
}

fn check_array<'a>(
    val: &'a Value,
    ctx: &str,
    min: usize,
    max: usize,
) -> Result<&'a [Value], CookError> {
    let arr = val
        .as_array()
        .filter(|a| a.len() >= min && a.len() <= max)
        .ok_or_else(|| CookError::Level(format!("{ctx}: expected {min}..{max} array items")))?;
    Ok(arr.as_slice())
}

/// Parse and strictly validate a v1 authored level JSON string (bounded to 64 KiB).
pub fn parse_level_json(
    raw: &str,
    file_name: &str,
    expected_stem: &str,
) -> Result<LevelData, CookError> {
    if raw.len() > 64 * 1024 {
        return Err(CookError::Level(format!(
            "{file_name}: exceeds 65536 bytes"
        )));
    }
    let val = parse_unique_json(raw).map_err(|e| CookError::Level(format!("{file_name}: {e}")))?;
    let map = check_fields(
        &val,
        file_name,
        &[
            "version", "id", "mode", "width", "height", "tiles", "spawns", "atlas", "surface",
            "surfaces",
        ],
        &[],
    )?;
    let version = check_int(&map["version"], &format!("{file_name}.version"), 1, 1)?;
    let id = check_asset_id(&map["id"], &format!("{file_name}.id"))?;
    if id != expected_stem {
        return Err(CookError::Level(format!(
            "{file_name}.id: must match the file name"
        )));
    }
    let mode = map["mode"]
        .as_str()
        .filter(|m| matches!(*m, "tile" | "platform"))
        .ok_or_else(|| CookError::Level(format!("{file_name}.mode: expected tile or platform")))?
        .to_string();
    let width = check_int(&map["width"], &format!("{file_name}.width"), 1, 64)?;
    let height = check_int(&map["height"], &format!("{file_name}.height"), 1, 64)?;

    let tiles_raw = check_array(
        &map["tiles"],
        &format!("{file_name}.tiles"),
        height as usize,
        height as usize,
    )?;
    let mut tiles = Vec::with_capacity(height as usize);
    for (idx, row_val) in tiles_raw.iter().enumerate() {
        let row = row_val
            .as_str()
            .filter(|r| r.len() == width as usize && r.bytes().all(|b| b == b'.' || b == b'#'))
            .ok_or_else(|| {
                CookError::Level(format!(
                    "{file_name}.tiles[{idx}]: expected width-matched . and # tiles"
                ))
            })?;
        tiles.push(row.to_string());
    }

    let atlas = check_asset_id(&map["atlas"], &format!("{file_name}.atlas"))?;
    let surface = check_asset_id(&map["surface"], &format!("{file_name}.surface"))?;

    let surfaces_raw = check_array(&map["surfaces"], &format!("{file_name}.surfaces"), 1, 16)?;
    let mut surface_ids = BTreeSet::new();
    let mut surfaces = Vec::with_capacity(surfaces_raw.len());
    for (idx, item) in surfaces_raw.iter().enumerate() {
        let key = format!("{file_name}.surfaces[{idx}]");
        let sm = check_fields(item, &key, &["id", "friction_q16", "restitution_q16"], &[])?;
        let sid = check_asset_id(&sm["id"], &format!("{key}.id"))?;
        if !surface_ids.insert(sid.clone()) {
            return Err(CookError::Level(format!("{key}.id: repeated surface ID")));
        }
        let friction_q16 = check_int(
            &sm["friction_q16"],
            &format!("{key}.friction_q16"),
            0,
            65536,
        )?;
        let restitution_q16 = check_int(
            &sm["restitution_q16"],
            &format!("{key}.restitution_q16"),
            0,
            65536,
        )?;
        surfaces.push(SurfaceData {
            id: sid,
            friction_q16,
            restitution_q16,
        });
    }
    if !surface_ids.contains(&surface) {
        return Err(CookError::Level(format!(
            "{file_name}.surface: unknown surface ID '{surface}'"
        )));
    }

    let spawns_raw = check_array(&map["spawns"], &format!("{file_name}.spawns"), 3, 4)?;
    let mut ids = BTreeSet::new();
    let mut kinds = BTreeSet::new();
    let mut positions = BTreeSet::new();
    let mut spawns = Vec::with_capacity(spawns_raw.len());
    for (idx, spawn_val) in spawns_raw.iter().enumerate() {
        let key = format!("{file_name}.spawns[{idx}]");
        let sm = check_fields(spawn_val, &key, &["id", "kind", "x", "y"], &["patrol"])?;
        let sid = check_int(&sm["id"], &format!("{key}.id"), 1, 65535)?;
        let x = check_int(&sm["x"], &format!("{key}.x"), 0, i64::from(width) - 1)?;
        let y = check_int(&sm["y"], &format!("{key}.y"), 0, i64::from(height) - 1)?;
        let kind = sm["kind"]
            .as_str()
            .filter(|k| matches!(*k, "player" | "key" | "exit" | "guard"))
            .ok_or_else(|| {
                CookError::Level(format!(
                    "{key}.kind: expected a distinct player, key, exit, or guard"
                ))
            })?
            .to_string();
        if !kinds.insert(kind.clone()) {
            return Err(CookError::Level(format!(
                "{key}.kind: expected a distinct player, key, exit, or guard"
            )));
        }
        if !ids.insert(sid) {
            return Err(CookError::Level(format!("{key}.id: repeated entity ID")));
        }
        if !positions.insert((x, y)) || tiles[y as usize].as_bytes()[x as usize] != b'.' {
            return Err(CookError::Level(format!(
                "{key}: spawn must occupy a distinct open tile"
            )));
        }
        let patrol_val = sm.get("patrol").unwrap_or(&Value::Null);
        let patrol = if kind != "guard" {
            if !patrol_val.is_null() {
                return Err(CookError::Level(format!(
                    "{key}.patrol: only guards can patrol"
                )));
            }
            None
        } else {
            let pm = check_fields(
                patrol_val,
                &format!("{key}.patrol"),
                &["first_x", "last_x", "period_ticks"],
                &[],
            )?;
            let first_x = check_int(
                &pm["first_x"],
                &format!("{key}.patrol.first_x"),
                0,
                i64::from(width) - 1,
            )?;
            let last_x = check_int(
                &pm["last_x"],
                &format!("{key}.patrol.last_x"),
                0,
                i64::from(width) - 1,
            )?;
            let period_ticks = check_int(
                &pm["period_ticks"],
                &format!("{key}.patrol.period_ticks"),
                1,
                65535,
            )?;
            let row_slice = &tiles[y as usize].as_bytes()[first_x as usize..=last_x as usize];
            if first_x >= last_x || !(first_x <= x && x <= last_x) || row_slice.contains(&b'#') {
                return Err(CookError::Level(format!(
                    "{key}.patrol: expected an open segment containing the guard"
                )));
            }
            Some(PatrolData {
                first_x,
                last_x,
                period_ticks,
            })
        };
        spawns.push(SpawnData {
            id: sid,
            kind,
            x,
            y,
            patrol,
        });
    }

    for required_kind in ["player", "key", "exit"] {
        if !kinds.contains(required_kind) {
            return Err(CookError::Level(format!(
                "{file_name}.spawns: expected one player, key, and exit"
            )));
        }
    }

    spawns.sort_by_key(|s| s.id);
    surfaces.sort_by(|a, b| a.id.cmp(&b.id));

    Ok(LevelData {
        version,
        id,
        mode,
        width,
        height,
        tiles,
        spawns,
        atlas,
        surface,
        surfaces,
    })
}

/// Extract Scout motion clip frame durations (`idle`, `walk`, `jump`, `crouch`).
pub fn motion_timing(clips: &Map<String, Value>) -> Result<BTreeMap<String, Vec<i32>>, CookError> {
    let mut timing = BTreeMap::new();
    for (name, expected_count) in MOTION_FRAMES {
        let frames = clips
            .get(name)
            .and_then(Value::as_array)
            .filter(|a| a.len() == expected_count)
            .ok_or_else(|| {
                CookError::Level(format!(
                    "Scout recipe: expected {expected_count} frames in '{name}'"
                ))
            })?;
        let mut durations = Vec::with_capacity(expected_count);
        for (idx, frame) in frames.iter().enumerate() {
            let dur = frame
                .as_object()
                .and_then(|o| o.get("duration_ms"))
                .and_then(|d| d.as_i64().filter(|_| !d.is_boolean()))
                .filter(|&d| (1..=60_000).contains(&d))
                .ok_or_else(|| {
                    CookError::Level(format!("Scout recipe: invalid duration in {name}[{idx}]"))
                })?;
            durations.push(dur as i32);
        }
        timing.insert(name.to_string(), durations);
    }
    Ok(timing)
}

/// Zero out authored jump root offsets in-place so physics owns vertical displacement.
pub fn normalize_jump(recipe_val: &mut Value) -> Result<(), CookError> {
    let jump = recipe_val
        .as_object_mut()
        .and_then(|o| o.get_mut("clips"))
        .and_then(Value::as_object_mut)
        .and_then(|c| c.get_mut("jump"))
        .and_then(Value::as_array_mut)
        .filter(|a| !a.is_empty())
        .ok_or_else(|| CookError::Level("Scout recipe: expected a jump clip".into()))?;
    for frame in jump.iter_mut() {
        let obj = frame.as_object_mut().ok_or_else(|| {
            CookError::Level("Scout recipe: jump frame must have valid offsets".into())
        })?;
        if let Some(offsets_val) = obj.get_mut("offsets") {
            let offsets = offsets_val.as_object_mut().ok_or_else(|| {
                CookError::Level("Scout recipe: jump frame must have valid offsets".into())
            })?;
            if let Some(root_val) = offsets.get_mut("root") {
                let valid = root_val.as_array().is_some_and(|a| {
                    a.len() == 2 && a.iter().all(|v| v.as_i64().is_some() && !v.is_boolean())
                });
                if !valid {
                    return Err(CookError::Level(
                        "Scout recipe: jump root must be an integer pair".into(),
                    ));
                }
                *root_val = serde_json::json!([0, 0]);
            }
        }
    }
    Ok(())
}

/// Map approved Scout idle body geometry to foot-relative Q16 tile offsets.
pub fn body_collider(atlas: &Value) -> Result<BodyCollider, CookError> {
    let body = atlas
        .pointer("/clips/idle/0/hitboxes/body")
        .and_then(Value::as_array)
        .filter(|a| a.len() == 4)
        .ok_or_else(|| CookError::Level("Scout atlas missing idle body hitbox".into()))?;
    let pivot = atlas
        .pointer("/pivot")
        .and_then(Value::as_array)
        .filter(|a| a.len() == 2)
        .ok_or_else(|| CookError::Level("Scout atlas missing pivot".into()))?;

    let x = body[0].as_i64().unwrap_or(0) as i32;
    let y = body[1].as_i64().unwrap_or(0) as i32;
    let width = body[2].as_i64().unwrap_or(0) as i32;
    let height = body[3].as_i64().unwrap_or(0) as i32;
    let pivot_x = pivot[0].as_i64().unwrap_or(0) as i32;
    let pivot_y = pivot[1].as_i64().unwrap_or(0) as i32;

    let scale = 65_536 / 32;
    let left = (x - pivot_x) * scale;
    let top = (y - pivot_y) * scale;
    let right = left + width * scale;
    let bottom = top + height * scale;

    if !((-65_536..0).contains(&left)
        && (1..=65_536).contains(&right)
        && (-65_536..0).contains(&top)
        && bottom == 0)
    {
        return Err(CookError::Level(
            "Scout idle body box must surround the foot pivot within one tile".into(),
        ));
    }
    if right - left > 65_536 {
        return Err(CookError::Level(
            "Scout idle body box exceeds one tile in width".into(),
        ));
    }
    Ok(BodyCollider {
        left,
        top,
        right,
        bottom,
    })
}
