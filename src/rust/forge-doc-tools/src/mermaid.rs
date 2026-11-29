//! Mermaid SVG rendering, XML safety validation, and hash manifest checking.

use crate::ports::{DocError, DocFsRequest, DocFsResponse, DocProcRequest, DocProcResponse};
use forge_core::io_client::IoClient;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Pinned `mermaid-rs-renderer` version string checked before rendering.
pub const EXPECTED_RENDERER: &str = "mmdr 0.3.1";

/// All 48 registered Mermaid diagram stems under `docs/architecture/diagrams/mermaid/`.
pub const MERMAID_SOURCES: [&str; 48] = [
    "m01-contracts",
    "m02-bootstrap",
    "m03-disk-request",
    "m04-system-phases",
    "m05-foundation-modules",
    "m06-foundation-interfaces",
    "m07-job-lifecycle",
    "m08-remote-admission",
    "m09-template-architecture",
    "m10-template-render",
    "m11-ide-inspection",
    "m12-remote-node-info",
    "m13-remote-ide-context",
    "m14-remote-ide-components",
    "m15-remote-ide-contracts",
    "m16-remote-ide-request",
    "m17-remote-ide-bootstrap",
    "m18-agent-implementation",
    "m19-ui-layout",
    "m20-ui-build-runtime",
    "m21-ui-request",
    "m22-ui-state",
    "m23-ui-trust",
    "m24-ui-contracts",
    "m25-ui-implementation",
    "m26-ui-components",
    "m27-ui-navigation",
    "m28-ui-transitions",
    "m29-ui-docs-handoff",
    "game-physics-tick",
    "game-physics-animation",
    "game-physics-authority",
    "game-asset-pipeline-cook",
    "game-asset-pipeline-load",
    "game-asset-pipeline-contract",
    "forge-worker-ownership",
    "forge-game-worker-handoff",
    "forge-studio-worker-lease",
    "coding-agent-ownership",
    "coding-agent-lifecycle",
    "coding-agent-completion",
    "coding-agent-takeover",
    "agent-usage-providers",
    "agent-usage-collection",
    "content-identity-data",
    "content-identity-components",
    "content-identity-native",
    "content-identity-external",
];

/// Options controlling one `mermaid-render` invocation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MermaidRenderOptions {
    pub root: PathBuf,
    pub renderer: String,
    pub check_only: bool,
    pub png_dir: Option<PathBuf>,
    pub sources: Vec<String>,
}

impl MermaidRenderOptions {
    pub fn default_for_root(root: PathBuf, renderer: String) -> Self {
        Self {
            root,
            renderer,
            check_only: false,
            png_dir: None,
            sources: MERMAID_SOURCES.iter().map(|s| (*s).to_string()).collect(),
        }
    }
}

/// Renderer metadata recorded in `render-manifest.json`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MermaidRendererMeta {
    pub name: String,
    pub version: String,
    pub installation: String,
    pub font: String,
    pub syntax_validator: String,
}

/// One rendered diagram entry in `render-manifest.json`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MermaidDiagramRecord {
    pub source: String,
    pub source_sha256: String,
    pub svg: String,
    pub svg_sha256: String,
}

/// Full `render-manifest.json` structure.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MermaidManifest {
    pub renderer: MermaidRendererMeta,
    pub inputs: BTreeMap<String, String>,
    pub diagrams: Vec<MermaidDiagramRecord>,
}

/// Summary returned by `render_mermaid`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MermaidRenderReport {
    pub count: usize,
    pub check_only: bool,
    pub manifest: MermaidManifest,
}

/// Compute lowercase hex SHA-256 digest.
pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let out = hasher.finalize();
    let mut hex = String::with_capacity(64);
    for b in out {
        hex.push_str(&format!("{b:02x}"));
    }
    hex
}

/// Pure SVG safety validation matching `render.py:validate_svg`.
///
/// Rejects non-SVG roots, `<script>` or `<foreignObject>` elements, `on*` event handler
/// attributes, external non-`#` `href` attributes, and leaked `file:///` URLs.
pub fn validate_svg_bytes(bytes: &[u8], file_label: &str) -> Result<(), DocError> {
    let text = std::str::from_utf8(bytes)
        .map_err(|_| DocError::Validation(format!("Invalid UTF-8 in {file_label}")))?;
    if text.contains("file:///") {
        return Err(DocError::Validation(format!(
            "Local filesystem URL leaked into {file_label}"
        )));
    }

    let mut pos = 0;
    let len = text.len();
    let mut saw_root = false;

    while let Some(rel_lt) = text[pos..].find('<') {
        let start = pos + rel_lt;
        let rest = &text[start + 1..];
        if rest.starts_with("!--") {
            let end = rest
                .find("-->")
                .ok_or_else(|| DocError::Validation(format!("Unclosed comment in {file_label}")))?;
            pos = start + 1 + end + 3;
            continue;
        }
        if rest.starts_with("![CDATA[") {
            let end = rest
                .find("]]>")
                .ok_or_else(|| DocError::Validation(format!("Unclosed CDATA in {file_label}")))?;
            pos = start + 1 + end + 3;
            continue;
        }
        if rest.starts_with('?') {
            let end = rest
                .find("?>")
                .ok_or_else(|| DocError::Validation(format!("Unclosed PI in {file_label}")))?;
            pos = start + 1 + end + 2;
            continue;
        }
        if rest.starts_with('!') {
            let end = rest
                .find('>')
                .ok_or_else(|| DocError::Validation(format!("Unclosed decl in {file_label}")))?;
            pos = start + 1 + end + 1;
            continue;
        }
        if rest.starts_with('/') {
            let end = rest
                .find('>')
                .ok_or_else(|| DocError::Validation(format!("Unclosed end tag in {file_label}")))?;
            pos = start + 1 + end + 1;
            continue;
        }

        let (tag_raw, attrs, after_gt) = parse_open_tag(text, start, file_label)?;
        let local_name = tag_raw.rsplit(':').next().unwrap_or(tag_raw);

        if !saw_root {
            saw_root = true;
            let has_svg_ns = attrs.iter().any(|(k, v)| {
                (*k == "xmlns" || k.starts_with("xmlns:")) && v == "http://www.w3.org/2000/svg"
            });
            if local_name != "svg" || !has_svg_ns {
                return Err(DocError::Validation(format!("Not SVG: {file_label}")));
            }
        }

        if local_name.eq_ignore_ascii_case("script")
            || local_name.eq_ignore_ascii_case("foreignObject")
        {
            return Err(DocError::Validation(format!(
                "Unexpected active/HTML content in {file_label}"
            )));
        }

        for (key, value) in &attrs {
            let key_local = key.rsplit(':').next().unwrap_or(key);
            if key.to_ascii_lowercase().starts_with("on")
                || key_local.to_ascii_lowercase().starts_with("on")
            {
                return Err(DocError::Validation(format!(
                    "Unexpected event handler in {file_label}"
                )));
            }
            if key_local == "href" && !value.starts_with('#') {
                return Err(DocError::Validation(format!(
                    "Unexpected external reference in {file_label}"
                )));
            }
        }

        pos = after_gt;
    }

    if !saw_root || pos > len {
        return Err(DocError::Validation(format!("Not SVG: {file_label}")));
    }
    Ok(())
}

type OpenTag<'a> = (&'a str, Vec<(&'a str, String)>, usize);

fn parse_open_tag<'a>(
    text: &'a str,
    lt_pos: usize,
    file_label: &str,
) -> Result<OpenTag<'a>, DocError> {
    let bytes = text.as_bytes();
    let mut i = lt_pos + 1;
    let name_start = i;
    while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'>' && bytes[i] != b'/'
    {
        i += 1;
    }
    if i == name_start {
        return Err(DocError::Validation(format!(
            "Malformed tag in {file_label}"
        )));
    }
    let tag_name = &text[name_start..i];
    let mut attrs = Vec::new();

    loop {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            return Err(DocError::Validation(format!(
                "Unclosed tag in {file_label}"
            )));
        }
        if bytes[i] == b'/' {
            i += 1;
            if i < bytes.len() && bytes[i] == b'>' {
                return Ok((tag_name, attrs, i + 1));
            }
            return Err(DocError::Validation(format!(
                "Malformed self-closing tag in {file_label}"
            )));
        }
        if bytes[i] == b'>' {
            return Ok((tag_name, attrs, i + 1));
        }

        let k_start = i;
        while i < bytes.len()
            && !bytes[i].is_ascii_whitespace()
            && bytes[i] != b'='
            && bytes[i] != b'>'
        {
            i += 1;
        }
        let key = &text[k_start..i];
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] != b'=' {
            return Err(DocError::Validation(format!(
                "Malformed attribute {key} in {file_label}"
            )));
        }
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() || (bytes[i] != b'"' && bytes[i] != b'\'') {
            return Err(DocError::Validation(format!(
                "Unquoted attribute {key} in {file_label}"
            )));
        }
        let quote = bytes[i];
        i += 1;
        let v_start = i;
        while i < bytes.len() && bytes[i] != quote {
            i += 1;
        }
        if i >= bytes.len() {
            return Err(DocError::Validation(format!(
                "Unterminated attribute {key} in {file_label}"
            )));
        }
        let value = text[v_start..i].to_string();
        i += 1;
        attrs.push((key, value));
    }
}

/// Render or `--check` Mermaid SVGs and hash manifest through injected `IoClient` ports.
pub fn render_mermaid<F, P>(
    fs: &F,
    proc_client: &P,
    options: &MermaidRenderOptions,
) -> Result<MermaidRenderReport, DocError>
where
    F: IoClient<Request = DocFsRequest, Response = DocFsResponse, Error = DocError>,
    P: IoClient<Request = DocProcRequest, Response = DocProcResponse, Error = DocError>,
{
    let ver = proc_client.execute(DocProcRequest {
        program: options.renderer.clone(),
        args: vec!["--version".to_string()],
        env_overrides: BTreeMap::new(),
    })?;
    if ver.exit_code != 0 {
        return Err(DocError::Process(format!(
            "renderer {} failed: {}",
            options.renderer,
            ver.stderr.trim()
        )));
    }
    let found_version = ver.stdout.trim();
    if found_version != EXPECTED_RENDERER {
        return Err(DocError::Validation(format!(
            "Expected {EXPECTED_RENDERER}, found {found_version}"
        )));
    }

    let validate = proc_client.execute(DocProcRequest {
        program: "node".to_string(),
        args: vec![options
            .root
            .join("validate.mjs")
            .to_string_lossy()
            .into_owned()],
        env_overrides: BTreeMap::new(),
    })?;
    if validate.exit_code != 0 {
        return Err(DocError::Process(format!(
            "validate.mjs failed: {}",
            validate.stderr.trim()
        )));
    }

    let temp_dir = match fs.execute(DocFsRequest::CreateTempDir {
        prefix: "forge-mermaid-".to_string(),
    })? {
        DocFsResponse::Path(p) => p,
        _ => return Err(DocError::Io("unexpected CreateTempDir response".into())),
    };

    let result = render_inside_temp(fs, proc_client, options, &temp_dir);
    let _ = fs.execute(DocFsRequest::RemoveDirAll(temp_dir));
    result
}

fn render_inside_temp<F, P>(
    fs: &F,
    proc_client: &P,
    options: &MermaidRenderOptions,
    temp_dir: &Path,
) -> Result<MermaidRenderReport, DocError>
where
    F: IoClient<Request = DocFsRequest, Response = DocFsResponse, Error = DocError>,
    P: IoClient<Request = DocProcRequest, Response = DocProcResponse, Error = DocError>,
{
    let mut env_overrides = BTreeMap::new();
    env_overrides.insert(
        "XDG_CACHE_HOME".to_string(),
        temp_dir.join("cache").to_string_lossy().into_owned(),
    );
    let config_path = options.root.join("mermaid-config.json");

    let mut built: Vec<(PathBuf, PathBuf, Vec<u8>)> = Vec::new();
    for stem in &options.sources {
        let source = options.root.join(format!("{stem}.mmd"));
        let svg_path = temp_dir.join(format!("{stem}.svg"));
        let args = vec![
            "-i".to_string(),
            source.to_string_lossy().into_owned(),
            "-o".to_string(),
            svg_path.to_string_lossy().into_owned(),
            "-e".to_string(),
            "svg".to_string(),
            "-c".to_string(),
            config_path.to_string_lossy().into_owned(),
        ];
        let out = proc_client.execute(DocProcRequest {
            program: options.renderer.clone(),
            args,
            env_overrides: env_overrides.clone(),
        })?;
        if out.exit_code != 0 {
            return Err(DocError::Process(format!(
                "mmdr failed on {stem}: {}",
                out.stderr.trim()
            )));
        }
        let svg_bytes = read_bytes(fs, &svg_path)?;
        validate_svg_bytes(&svg_bytes, &format!("{stem}.svg"))?;

        if let Some(png_dir) = &options.png_dir {
            fs.execute(DocFsRequest::CreateDirAll(png_dir.clone()))?;
            let png_args = vec![
                "-i".to_string(),
                source.to_string_lossy().into_owned(),
                "-o".to_string(),
                png_dir
                    .join(format!("{stem}.png"))
                    .to_string_lossy()
                    .into_owned(),
                "-e".to_string(),
                "png".to_string(),
                "-c".to_string(),
                config_path.to_string_lossy().into_owned(),
            ];
            let png_out = proc_client.execute(DocProcRequest {
                program: options.renderer.clone(),
                args: png_args,
                env_overrides: env_overrides.clone(),
            })?;
            if png_out.exit_code != 0 {
                return Err(DocError::Process(format!(
                    "mmdr png failed on {stem}: {}",
                    png_out.stderr.trim()
                )));
            }
        }
        built.push((source, svg_path, svg_bytes));
    }

    let mut inputs = BTreeMap::new();
    for name in [
        "package.json",
        "package-lock.json",
        "mermaid-config.json",
        "validate.mjs",
    ] {
        let data = read_bytes(fs, &options.root.join(name))?;
        inputs.insert(name.to_string(), sha256_hex(&data));
    }

    let mut diagrams = Vec::with_capacity(built.len());
    for (source, svg_path, svg_bytes) in &built {
        let src_bytes = read_bytes(fs, source)?;
        let src_name = source
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default()
            .to_string();
        let svg_name = svg_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default()
            .to_string();
        diagrams.push(MermaidDiagramRecord {
            source: src_name,
            source_sha256: sha256_hex(&src_bytes),
            svg: format!("images/{svg_name}"),
            svg_sha256: sha256_hex(svg_bytes),
        });
    }

    let manifest = MermaidManifest {
        renderer: MermaidRendererMeta {
            name: "mermaid-rs-renderer".to_string(),
            version: "0.3.1".to_string(),
            installation: "crates.io package with its published Cargo.lock (--locked)".to_string(),
            font: "DejaVu Sans (installed locally, not embedded)".to_string(),
            syntax_validator: "official mermaid 12.2.0 with jsdom 30.1.3".to_string(),
        },
        inputs,
        diagrams,
    };

    let manifest_path = options.root.join("render-manifest.json");
    if options.check_only {
        for (_, svg_path, svg_bytes) in &built {
            let name = svg_path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or_default();
            let tracked = options.root.join("images").join(name);
            if !is_file(fs, &tracked)? || read_bytes(fs, &tracked)? != *svg_bytes {
                return Err(DocError::Validation(format!(
                    "Stale or environment-different SVG: {name}; render, inspect and commit source/image together"
                )));
            }
        }
        if !is_file(fs, &manifest_path)? {
            return Err(DocError::Validation(
                "Render inputs or manifest differ; review and regenerate".into(),
            ));
        }
        let tracked_manifest: MermaidManifest =
            serde_json::from_slice(&read_bytes(fs, &manifest_path)?)
                .map_err(|e| DocError::Validation(format!("Invalid manifest JSON: {e}")))?;
        if tracked_manifest != manifest {
            return Err(DocError::Validation(
                "Render inputs or manifest differ; review and regenerate".into(),
            ));
        }
    } else {
        fs.execute(DocFsRequest::CreateDirAll(options.root.join("images")))?;
        for (_, svg_path, svg_bytes) in &built {
            let name = svg_path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or_default();
            fs.execute(DocFsRequest::WriteBytes {
                path: options.root.join("images").join(name),
                bytes: svg_bytes.clone(),
            })?;
        }
        let mut json = serde_json::to_string_pretty(&manifest)
            .map_err(|e| DocError::Validation(e.to_string()))?;
        json.push('\n');
        fs.execute(DocFsRequest::WriteBytes {
            path: manifest_path,
            bytes: json.into_bytes(),
        })?;
    }

    Ok(MermaidRenderReport {
        count: options.sources.len(),
        check_only: options.check_only,
        manifest,
    })
}

fn read_bytes<F>(fs: &F, path: &Path) -> Result<Vec<u8>, DocError>
where
    F: IoClient<Request = DocFsRequest, Response = DocFsResponse, Error = DocError>,
{
    match fs.execute(DocFsRequest::ReadBytes(path.to_path_buf()))? {
        DocFsResponse::Bytes(b) => Ok(b),
        _ => Err(DocError::Io("unexpected ReadBytes response".into())),
    }
}

fn is_file<F>(fs: &F, path: &Path) -> Result<bool, DocError>
where
    F: IoClient<Request = DocFsRequest, Response = DocFsResponse, Error = DocError>,
{
    match fs.execute(DocFsRequest::IsFile(path.to_path_buf()))? {
        DocFsResponse::Bool(v) => Ok(v),
        _ => Err(DocError::Io("unexpected IsFile response".into())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_svg_accepts_clean_svg_and_rejects_active_or_external_content() {
        let clean = br##"<svg xmlns="http://www.w3.org/2000/svg"><a href="#local"/><rect width="10" height="10"/></svg>"##;
        assert!(validate_svg_bytes(clean, "ok.svg").is_ok());

        let script = br#"<svg xmlns="http://www.w3.org/2000/svg"><script>alert(1)</script></svg>"#;
        assert!(validate_svg_bytes(script, "bad.svg").is_err());

        let fo = br#"<svg xmlns="http://www.w3.org/2000/svg"><foreignObject/></svg>"#;
        assert!(validate_svg_bytes(fo, "bad.svg").is_err());

        let onclick = br#"<svg xmlns="http://www.w3.org/2000/svg"><rect onclick="x()"/></svg>"#;
        assert!(validate_svg_bytes(onclick, "bad.svg").is_err());

        let ext = br#"<svg xmlns="http://www.w3.org/2000/svg"><image xlink:href="https://evil.example/a.png"/></svg>"#;
        assert!(validate_svg_bytes(ext, "bad.svg").is_err());

        let leaked =
            br#"<svg xmlns="http://www.w3.org/2000/svg"><!-- file:///etc/passwd --></svg>"#;
        assert!(validate_svg_bytes(leaked, "bad.svg").is_err());
    }
}
