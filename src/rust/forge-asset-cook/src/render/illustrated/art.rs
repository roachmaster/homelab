//! Part-local SVG artwork composition and supersampled 4x atlas export (port of `illustrated.py`).

use crate::error::CookError;
use crate::recipe::{check_entries, check_sequence, PartPose, Recipe};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};

use super::xml::*;

pub(super) fn read_frame_parts(
    skin: &Map<String, Value>,
    recipe: &Recipe,
    field: &str,
) -> Result<BTreeMap<(String, usize), BTreeSet<String>>, CookError> {
    let mut out = BTreeMap::new();
    let Some(val) = skin.get(field) else {
        return Ok(out);
    };
    for (clip, frames_val) in check_entries(val, field, 64, true)? {
        let Some(clip_frames) = recipe.clip(clip) else {
            return Err(CookError::Recipe(format!(
                "{field} has unknown ID '{clip}'"
            )));
        };
        let frames_map = frames_val.as_object().ok_or_else(|| {
            CookError::Recipe(format!(
                "{field}.{clip} must be an object keyed by frame index"
            ))
        })?;
        for (key, parts_val) in frames_map {
            let ctx = format!("{field}.{clip}.{key}");
            let valid_idx = (key == "0"
                || (!key.is_empty()
                    && key.len() <= 3
                    && key.as_bytes()[0].is_ascii_digit()
                    && key.as_bytes()[0] != b'0'
                    && key.bytes().all(|b| b.is_ascii_digit())))
                && key.parse::<usize>().is_ok_and(|n| n < clip_frames.len());
            if !valid_idx {
                return Err(CookError::Recipe(format!(
                    "{ctx} does not name an existing frame"
                )));
            }
            let idx = key.parse::<usize>().unwrap();
            let seq = check_sequence(parts_val, &ctx, 1, recipe.parts.len())?;
            let mut set = BTreeSet::new();
            for item in seq {
                let p = item
                    .as_str()
                    .filter(|p| recipe.parts.contains_key(*p))
                    .ok_or_else(|| CookError::Recipe(format!("{ctx} has unknown ID {item}")))?;
                if !set.insert(p.to_string()) {
                    return Err(CookError::Recipe(format!("{ctx} repeats a part")));
                }
            }
            out.insert((clip.clone(), idx), set);
        }
    }
    Ok(out)
}

pub(super) fn load_art(
    svg_text: &str,
    label: &str,
    view: &str,
    recipe: &Recipe,
    definitions: &mut Vec<XmlElem>,
) -> Result<LoadedView, CookError> {
    let art = parse_xml(svg_text, label)?;
    let groups: Vec<&XmlElem> = art
        .children
        .iter()
        .filter(|c| c.local_name() == "g")
        .collect();
    if art.local_name() != "svg" || groups.len() != 1 {
        return Err(CookError::Recipe(format!(
            "{label} must contain one SVG paint group"
        )));
    }
    let expected = [
        0.0,
        0.0,
        recipe.canvas.width as f64,
        recipe.canvas.height as f64,
    ];
    let vb: Vec<f64> = art
        .get_attr("viewBox")
        .unwrap_or("")
        .split(|c: char| c.is_ascii_whitespace() || c == ',')
        .filter(|s| !s.is_empty())
        .map(|s| s.parse::<f64>())
        .collect::<Result<Vec<_>, _>>()
        .unwrap_or_default();
    if vb.as_slice() != expected {
        return Err(CookError::Recipe(format!(
            "{label} must have viewBox=\"0 0 {} {}\"",
            recipe.canvas.width, recipe.canvas.height
        )));
    }

    let paint = groups[0];
    let mut seen_parts = BTreeSet::new();
    let mut ordered_parts: Vec<(String, XmlElem)> = Vec::new();
    for node in &paint.children {
        if node.local_name() != "g" {
            return Err(CookError::Recipe(format!(
                "{label} paint group must contain only named part groups"
            )));
        }
        let part = node
            .get_attr("id")
            .filter(|id| recipe.parts.contains_key(*id))
            .ok_or_else(|| CookError::Recipe(format!("{label} has unknown part ID")))?
            .to_string();
        if !seen_parts.insert(part.clone()) {
            return Err(CookError::Recipe(format!("{label} repeats part '{part}'")));
        }
        ordered_parts.push((part, node.clone()));
    }
    if ordered_parts.is_empty() {
        return Err(CookError::Recipe(format!(
            "{label} needs at least one part group"
        )));
    }

    let mut local_defs: Vec<XmlElem> = Vec::new();
    for child in &art.children {
        if child.local_name() == "defs" {
            local_defs.extend(child.children.iter().cloned());
        }
    }
    let mut local_ids = Vec::new();
    for item in &local_defs {
        collect_ids(item, &mut local_ids);
    }
    let mut renames = BTreeMap::new();
    for id in &local_ids {
        if renames
            .insert(id.clone(), format!("paint-{view}-{id}"))
            .is_some()
        {
            return Err(CookError::Recipe(format!(
                "{label} contains duplicate SVG definition IDs"
            )));
        }
    }
    for mut def in local_defs {
        scope_paint(&mut def, &renames, label)?;
        definitions.push(def);
    }

    let mut parts_variants = Vec::with_capacity(ordered_parts.len());
    for (part, mut node) in ordered_parts {
        node.remove_attr("id");
        node.remove_attr("transform");
        if has_any_id(&node) {
            return Err(CookError::Recipe(format!(
                "{label} places an ID inside part '{part}'; put reusable shapes in defs"
            )));
        }
        scope_paint(&mut node, &renames, label)?;
        let mut grips_found = BTreeSet::new();
        collect_grips(&node, &mut grips_found);
        for g in &grips_found {
            if g != "idle" && g != "grab" {
                return Err(CookError::Recipe(format!(
                    "{label} part '{part}' uses an unknown grip"
                )));
            }
        }
        let mut variants = BTreeMap::new();
        variants.insert(
            "idle".to_string(),
            add_art_variant(definitions, &node, view, &part, "idle"),
        );
        if grips_found.contains("grab") {
            variants.insert(
                "grab".to_string(),
                add_art_variant(definitions, &node, view, &part, "grab"),
            );
        }
        parts_variants.push((part, variants));
    }

    let mut shared = XmlElem::new(
        &paint.tag,
        paint
            .attrs
            .iter()
            .filter(|(k, _)| k != "id")
            .cloned()
            .collect(),
    );
    scope_paint(&mut shared, &renames, label)?;

    Ok(LoadedView {
        shared_attrs: shared.attrs,
        parts: parts_variants,
    })
}

fn collect_ids(node: &XmlElem, out: &mut Vec<String>) {
    if let Some(id) = node.get_attr("id") {
        out.push(id.to_string());
    }
    for c in &node.children {
        collect_ids(c, out);
    }
}

fn has_any_id(node: &XmlElem) -> bool {
    if node.get_attr("id").is_some() {
        return true;
    }
    node.children.iter().any(has_any_id)
}

fn collect_grips(node: &XmlElem, out: &mut BTreeSet<String>) {
    if let Some(g) = node.get_attr("data-grip") {
        out.insert(g.to_string());
    }
    for c in &node.children {
        collect_grips(c, out);
    }
}

fn scope_paint(
    node: &mut XmlElem,
    renames: &BTreeMap<String, String>,
    label: &str,
) -> Result<(), CookError> {
    if !STATIC_LOCAL_TAGS.contains(&node.local_name()) {
        return Err(CookError::Recipe(format!(
            "{label} contains unsupported SVG element '{}'",
            node.tag
        )));
    }
    for (key, value) in &mut node.attrs {
        let local_key = key.rsplit(':').next().unwrap_or(key);
        if key == "id" {
            let renamed = renames.get(value.as_str()).ok_or_else(|| {
                CookError::Recipe(format!(
                    "{label} references unknown local SVG paint '{value}'"
                ))
            })?;
            *value = renamed.clone();
        } else if local_key == "href" {
            let Some(target) = value.strip_prefix('#') else {
                return Err(CookError::Recipe(format!(
                    "{label} SVG references must be local"
                )));
            };
            let renamed = renames.get(target).ok_or_else(|| {
                CookError::Recipe(format!(
                    "{label} references unknown local SVG paint '{target}'"
                ))
            })?;
            *value = format!("#{renamed}");
        } else if value.contains("url(") {
            *value = rewrite_url_paints(value, renames, label)?;
        }
    }
    for child in &mut node.children {
        scope_paint(child, renames, label)?;
    }
    Ok(())
}

fn rewrite_url_paints(
    value: &str,
    renames: &BTreeMap<String, String>,
    label: &str,
) -> Result<String, CookError> {
    let mut out = String::with_capacity(value.len());
    let mut rest = value;
    while let Some(pos) = rest.find("url(") {
        out.push_str(&rest[..pos]);
        let after = &rest[pos + 4..];
        let Some(end) = after.find(')') else {
            return Err(CookError::Recipe(format!(
                "{label} SVG paint references must be local"
            )));
        };
        let inner = after[..end].trim().trim_matches(|c| c == '\'' || c == '"');
        let Some(name) = inner.strip_prefix('#') else {
            return Err(CookError::Recipe(format!(
                "{label} SVG paint references must be local"
            )));
        };
        if name.is_empty()
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        {
            return Err(CookError::Recipe(format!(
                "{label} SVG paint references must be local"
            )));
        }
        let renamed = renames.get(name).ok_or_else(|| {
            CookError::Recipe(format!(
                "{label} references unknown local SVG paint '{name}'"
            ))
        })?;
        out.push_str(&format!("url(#{renamed})"));
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

fn add_art_variant(
    definitions: &mut Vec<XmlElem>,
    source: &XmlElem,
    view: &str,
    part: &str,
    grip: &str,
) -> String {
    let mut art = source.clone();
    let name = format!("art-{view}-{part}-{grip}");
    art.set_attr("id", name.clone());
    apply_grip_visibility(&mut art, grip);
    definitions.push(art);
    name
}

pub(super) fn apply_grip_visibility(node: &mut XmlElem, active_grip: &str) {
    if let Some(state) = node.remove_attr("data-grip") {
        if state == active_grip {
            node.remove_attr("display");
        } else {
            node.set_attr("display", "none".to_string());
        }
    }
    for c in &mut node.children {
        apply_grip_visibility(c, active_grip);
    }
}

pub(crate) fn paint_frame(
    sheet: &mut XmlElem,
    location: (i32, i32),
    size: (i32, i32),
    view: &LoadedView,
    poses: &BTreeMap<String, PartPose>,
    grips: &BTreeSet<String>,
    hidden: &BTreeSet<String>,
) -> Result<(), CookError> {
    let (x, y) = location;
    let (width, height) = size;
    let known_parts: BTreeSet<&str> = view.parts.iter().map(|(p, _)| p.as_str()).collect();
    let missing: Vec<String> = grips
        .union(hidden)
        .filter(|p| !known_parts.contains(p.as_str()))
        .cloned()
        .collect();
    if !missing.is_empty() {
        return Err(CookError::Recipe(format!(
            "illustrated view is missing overridden parts: {}",
            missing.join(", ")
        )));
    }

    let mut cell = XmlElem::new(
        "svg",
        vec![
            ("x".into(), x.to_string()),
            ("y".into(), y.to_string()),
            ("width".into(), width.to_string()),
            ("height".into(), height.to_string()),
            ("viewBox".into(), format!("0 0 {width} {height}")),
            ("overflow".into(), "hidden".into()),
        ],
    );
    let mut paint = XmlElem::new("g", view.shared_attrs.clone());
    for (part, variants) in &view.parts {
        let grip = if grips.contains(part) { "grab" } else { "idle" };
        let Some(ref_id) = variants.get(grip) else {
            return Err(CookError::Recipe(format!(
                "illustrated part '{part}' needs grab artwork"
            )));
        };
        if hidden.contains(part) {
            continue;
        }
        let pose = poses[part];
        let translate = format!(
            "translate({} {})",
            format_coord(pose.x),
            format_coord(pose.y)
        );
        let mirror = if pose.flip_x { " scale(-1 1)" } else { "" };
        paint.children.push(XmlElem::new(
            "use",
            vec![
                ("xlink:href".into(), format!("#{ref_id}")),
                (
                    "transform".into(),
                    format!("{translate}{mirror} rotate({})", pose.angle),
                ),
            ],
        ));
    }
    cell.children.push(paint);
    sheet.children.push(cell);
    Ok(())
}

pub(super) fn format_coord(v: f64) -> String {
    if (v - v.round()).abs() < 1e-9 {
        format!("{}", v.round() as i64)
    } else {
        let s = format!("{v:.10}");
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    }
}
