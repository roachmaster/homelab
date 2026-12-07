use crate::ports::{DocError, DocFsRequest, DocFsResponse, DocProcRequest, DocProcResponse};
use forge_core::io_client::IoClient;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use super::hash::sha256_hex;
use super::sources::EXPECTED_RENDERER;
use super::svg::validate_svg_bytes;
use super::types::{
    MermaidDiagramRecord, MermaidManifest, MermaidRenderOptions, MermaidRenderReport,
    MermaidRendererMeta,
};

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
