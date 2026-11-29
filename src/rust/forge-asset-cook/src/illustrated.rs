//! Part-local SVG artwork composition and supersampled 4x atlas export (port of `illustrated.py`).

use crate::error::CookError;
use crate::json_strict::parse_unique_json;
use crate::png::parse_png_dimensions;
use crate::ports::{AssetFsRequest, AssetFsResponse, RasterProcRequest, RasterProcResponse};
use crate::recipe::{
    check_entries, check_fields, check_integer, check_sequence, frame_hitboxes, frame_poses,
    PartPose, Recipe,
};
use forge_core::io_client::IoClient;
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

const SVG_NS: &str = "http://www.w3.org/2000/svg";
const XLINK_NS: &str = "http://www.w3.org/1999/xlink";

const STATIC_LOCAL_TAGS: [&str; 15] = [
    "g",
    "path",
    "rect",
    "circle",
    "ellipse",
    "line",
    "polygon",
    "polyline",
    "use",
    "linearGradient",
    "radialGradient",
    "stop",
    "clipPath",
    "mask",
    "defs",
];

/// Lightweight pure-Rust XML element tree for static SVG manipulation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct XmlElem {
    pub tag: String,
    pub attrs: Vec<(String, String)>,
    pub children: Vec<XmlElem>,
}

impl XmlElem {
    fn new(tag: &str, attrs: Vec<(String, String)>) -> Self {
        Self {
            tag: tag.to_string(),
            attrs,
            children: Vec::new(),
        }
    }

    fn local_name(&self) -> &str {
        self.tag.rsplit(':').next().unwrap_or(&self.tag)
    }

    fn get_attr(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }

    fn set_attr(&mut self, name: &str, value: String) {
        if let Some((_, v)) = self.attrs.iter_mut().find(|(k, _)| k == name) {
            *v = value;
        } else {
            self.attrs.push((name.to_string(), value));
        }
    }

    fn remove_attr(&mut self, name: &str) -> Option<String> {
        let pos = self.attrs.iter().position(|(k, _)| k == name)?;
        Some(self.attrs.remove(pos).1)
    }

    fn serialize(&self, out: &mut String) {
        out.push('<');
        out.push_str(&self.tag);
        for (k, v) in &self.attrs {
            out.push(' ');
            out.push_str(k);
            out.push_str("=\"");
            write_xml_escaped(v, out);
            out.push('"');
        }
        if self.children.is_empty() {
            out.push_str("/>");
        } else {
            out.push('>');
            for child in &self.children {
                child.serialize(out);
            }
            out.push_str("</");
            out.push_str(&self.tag);
            out.push('>');
        }
    }
}

fn write_xml_escaped(s: &str, out: &mut String) {
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(ch),
        }
    }
}

fn unescape_xml(s: &str) -> String {
    s.replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

fn parse_xml(input: &str, label: &str) -> Result<XmlElem, CookError> {
    let bytes = input.as_bytes();
    let mut i = 0;
    let mut stack: Vec<XmlElem> = Vec::new();
    let mut root: Option<XmlElem> = None;

    while i < bytes.len() {
        let Some(rel) = input[i..].find('<') else {
            break;
        };
        i += rel;
        let rest = &input[i + 1..];
        if rest.starts_with("!--") {
            let end = rest
                .find("-->")
                .ok_or_else(|| CookError::Recipe(format!("{label}: unclosed XML comment")))?;
            i += 1 + end + 3;
            continue;
        }
        if rest.starts_with('?') {
            let end = rest
                .find("?>")
                .ok_or_else(|| CookError::Recipe(format!("{label}: unclosed XML PI")))?;
            i += 1 + end + 2;
            continue;
        }
        if rest.starts_with('!') {
            let end = rest
                .find('>')
                .ok_or_else(|| CookError::Recipe(format!("{label}: unclosed XML decl")))?;
            i += 1 + end + 1;
            continue;
        }
        if rest.starts_with('/') {
            let end = rest
                .find('>')
                .ok_or_else(|| CookError::Recipe(format!("{label}: unclosed end tag")))?;
            let close_name = rest[1..end].trim();
            let elem = stack.pop().ok_or_else(|| {
                CookError::Recipe(format!("{label}: unexpected closing tag </{close_name}>"))
            })?;
            if elem.tag != close_name {
                return Err(CookError::Recipe(format!(
                    "{label}: mismatched closing tag </{close_name}> for <{}>",
                    elem.tag
                )));
            }
            if let Some(parent) = stack.last_mut() {
                parent.children.push(elem);
            } else {
                root = Some(elem);
            }
            i += 1 + end + 1;
            continue;
        }

        let (elem, self_closing, next) = parse_open_elem(input, i, label)?;
        i = next;
        if self_closing {
            if let Some(parent) = stack.last_mut() {
                parent.children.push(elem);
            } else {
                root = Some(elem);
            }
        } else {
            stack.push(elem);
        }
    }

    if !stack.is_empty() {
        return Err(CookError::Recipe(format!("{label}: unclosed XML element")));
    }
    root.ok_or_else(|| CookError::Recipe(format!("{label}: empty SVG document")))
}

fn parse_open_elem(
    input: &str,
    lt: usize,
    label: &str,
) -> Result<(XmlElem, bool, usize), CookError> {
    let bytes = input.as_bytes();
    let mut i = lt + 1;
    let t_start = i;
    while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'>' && bytes[i] != b'/'
    {
        i += 1;
    }
    let tag = input[t_start..i].to_string();
    let mut attrs = Vec::new();
    loop {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            return Err(CookError::Recipe(format!("{label}: unclosed tag <{tag}>")));
        }
        if bytes[i] == b'/' {
            i += 1;
            if i < bytes.len() && bytes[i] == b'>' {
                return Ok((
                    XmlElem {
                        tag,
                        attrs,
                        children: Vec::new(),
                    },
                    true,
                    i + 1,
                ));
            }
            return Err(CookError::Recipe(format!(
                "{label}: malformed self-closing tag"
            )));
        }
        if bytes[i] == b'>' {
            return Ok((
                XmlElem {
                    tag,
                    attrs,
                    children: Vec::new(),
                },
                false,
                i + 1,
            ));
        }

        let k_start = i;
        while i < bytes.len()
            && !bytes[i].is_ascii_whitespace()
            && bytes[i] != b'='
            && bytes[i] != b'>'
        {
            i += 1;
        }
        let key = input[k_start..i].to_string();
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] != b'=' {
            return Err(CookError::Recipe(format!("{label}: malformed attr {key}")));
        }
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() || (bytes[i] != b'"' && bytes[i] != b'\'') {
            return Err(CookError::Recipe(format!("{label}: unquoted attr {key}")));
        }
        let quote = bytes[i];
        i += 1;
        let v_start = i;
        while i < bytes.len() && bytes[i] != quote {
            i += 1;
        }
        if i >= bytes.len() {
            return Err(CookError::Recipe(format!(
                "{label}: unterminated attr {key}"
            )));
        }
        let val = unescape_xml(&input[v_start..i]);
        i += 1;
        attrs.push((key, val));
    }
}

pub(crate) struct LoadedView {
    pub shared_attrs: Vec<(String, String)>,
    pub parts: Vec<(String, BTreeMap<String, String>)>,
}

pub(crate) struct LoadedSkin {
    pub views: BTreeMap<String, LoadedView>,
    pub grips: BTreeMap<(String, usize), BTreeSet<String>>,
    pub hidden: BTreeMap<(String, usize), BTreeSet<String>>,
}

/// Pure assembled SVG sheet + manifest JSON before external rasterization.
#[derive(Clone, Debug)]
pub struct IllustratedSvgOutput {
    pub svg: String,
    pub logical_size: [u32; 2],
    pub scaled_size: [u32; 2],
    pub working_size: [u32; 2],
    pub manifest: Value,
}

/// Completed illustrated atlas export.
#[derive(Clone, Debug)]
pub struct IllustratedManifest {
    pub manifest: Value,
}

pub(crate) fn load_skin<F>(
    fs: &F,
    skin_path: &Path,
    recipe: &Recipe,
    definitions: &mut Vec<XmlElem>,
) -> Result<LoadedSkin, CookError>
where
    F: IoClient<Request = AssetFsRequest, Response = AssetFsResponse, Error = CookError>,
{
    let raw_bytes = read_bytes(fs, skin_path)?;
    let raw_str = std::str::from_utf8(&raw_bytes)
        .map_err(|_| CookError::Recipe("illustrated skin must be valid UTF-8".into()))?;
    let skin_val = parse_unique_json(raw_str)?;
    let skin_map = check_fields(
        &skin_val,
        "illustrated skin",
        &["version", "views"],
        &["grips", "hidden"],
    )?;
    let _ = check_integer(&skin_map["version"], 1, 1, "illustrated skin version")?;

    let mut needed: BTreeSet<String> = BTreeSet::new();
    for (_, frames) in &recipe.clips {
        for frame in frames {
            needed.insert(frame.view.clone().unwrap_or_else(|| "side".to_string()));
        }
    }

    let files = check_entries(&skin_map["views"], "illustrated views", 64, false)?;
    let missing: Vec<String> = needed
        .iter()
        .filter(|v| !files.contains_key(*v))
        .cloned()
        .collect();
    if !missing.is_empty() {
        return Err(CookError::Recipe(format!(
            "illustrated skin is missing views: {}",
            missing.join(", ")
        )));
    }

    let parent_dir = skin_path.parent().unwrap_or_else(|| Path::new("."));
    let mut views = BTreeMap::new();
    for (view_name, src_val) in files {
        let src_rel = src_val.as_str().filter(|s| !s.is_empty()).ok_or_else(|| {
            CookError::Recipe(format!(
                "illustrated view '{view_name}' must name an SVG file"
            ))
        })?;
        let svg_path = parent_dir.join(src_rel);
        let svg_bytes = read_bytes(fs, &svg_path)?;
        let svg_str = std::str::from_utf8(&svg_bytes)
            .map_err(|_| CookError::Recipe(format!("{}: invalid UTF-8", svg_path.display())))?;
        let loaded = load_art(
            svg_str,
            &svg_path.display().to_string(),
            view_name,
            recipe,
            definitions,
        )?;
        views.insert(view_name.clone(), loaded);
    }

    let grips = read_frame_parts(skin_map, recipe, "grips")?;
    let hidden = read_frame_parts(skin_map, recipe, "hidden")?;

    Ok(LoadedSkin {
        views,
        grips,
        hidden,
    })
}

fn read_frame_parts(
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

fn load_art(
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

fn apply_grip_visibility(node: &mut XmlElem, active_grip: &str) {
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

fn format_coord(v: f64) -> String {
    if (v - v.round()).abs() < 1e-9 {
        format!("{}", v.round() as i64)
    } else {
        let s = format!("{v:.10}");
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    }
}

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

fn read_bytes<F>(fs: &F, path: &Path) -> Result<Vec<u8>, CookError>
where
    F: IoClient<Request = AssetFsRequest, Response = AssetFsResponse, Error = CookError>,
{
    match fs.execute(AssetFsRequest::ReadBytes(path.to_path_buf()))? {
        AssetFsResponse::Bytes(b) => Ok(b),
        _ => Err(CookError::Io("unexpected ReadBytes response".into())),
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

fn resolve_exe<F>(fs: &F, name: &str) -> Result<Option<std::path::PathBuf>, CookError>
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

fn create_temp_dir<F>(fs: &F, parent: &Path, prefix: &str) -> Result<std::path::PathBuf, CookError>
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
