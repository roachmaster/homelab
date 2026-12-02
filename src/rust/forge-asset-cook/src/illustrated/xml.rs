//! Part-local SVG artwork composition and supersampled 4x atlas export (port of `illustrated.py`).

use crate::error::CookError;
use crate::json_strict::parse_unique_json;
use crate::ports::{AssetFsRequest, AssetFsResponse};
use crate::recipe::{check_entries, check_fields, check_integer, Recipe};
use forge_core::io_client::IoClient;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

pub(super) const SVG_NS: &str = "http://www.w3.org/2000/svg";
pub(super) const XLINK_NS: &str = "http://www.w3.org/1999/xlink";

pub(super) const STATIC_LOCAL_TAGS: [&str; 15] = [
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
    pub(super) fn new(tag: &str, attrs: Vec<(String, String)>) -> Self {
        Self {
            tag: tag.to_string(),
            attrs,
            children: Vec::new(),
        }
    }

    pub(super) fn local_name(&self) -> &str {
        self.tag.rsplit(':').next().unwrap_or(&self.tag)
    }

    pub(super) fn get_attr(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }

    pub(super) fn set_attr(&mut self, name: &str, value: String) {
        if let Some((_, v)) = self.attrs.iter_mut().find(|(k, _)| k == name) {
            *v = value;
        } else {
            self.attrs.push((name.to_string(), value));
        }
    }

    pub(super) fn remove_attr(&mut self, name: &str) -> Option<String> {
        let pos = self.attrs.iter().position(|(k, _)| k == name)?;
        Some(self.attrs.remove(pos).1)
    }

    pub(super) fn serialize(&self, out: &mut String) {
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

pub(super) fn write_xml_escaped(s: &str, out: &mut String) {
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

pub(super) fn unescape_xml(s: &str) -> String {
    s.replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

pub(super) fn parse_xml(input: &str, label: &str) -> Result<XmlElem, CookError> {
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

pub(super) fn parse_open_elem(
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

use super::art::{load_art, read_frame_parts};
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

pub(super) fn read_bytes<F>(fs: &F, path: &Path) -> Result<Vec<u8>, CookError>
where
    F: IoClient<Request = AssetFsRequest, Response = AssetFsResponse, Error = CookError>,
{
    match fs.execute(AssetFsRequest::ReadBytes(path.to_path_buf()))? {
        AssetFsResponse::Bytes(b) => Ok(b),
        _ => Err(CookError::Io("unexpected ReadBytes response".into())),
    }
}

pub(super) fn is_dir<F>(fs: &F, path: &Path) -> Result<bool, CookError>
where
    F: IoClient<Request = AssetFsRequest, Response = AssetFsResponse, Error = CookError>,
{
    match fs.execute(AssetFsRequest::IsDir(path.to_path_buf()))? {
        AssetFsResponse::Bool(v) => Ok(v),
        _ => Err(CookError::Io("unexpected IsDir response".into())),
    }
}

pub(super) fn resolve_exe<F>(fs: &F, name: &str) -> Result<Option<std::path::PathBuf>, CookError>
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

pub(super) fn create_temp_dir<F>(
    fs: &F,
    parent: &Path,
    prefix: &str,
) -> Result<std::path::PathBuf, CookError>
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
