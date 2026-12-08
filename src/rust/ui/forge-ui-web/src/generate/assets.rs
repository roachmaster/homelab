//! Asset bundle configuration, factory registration, and template rendering.
use super::{
    component::{Component, Document},
    css, html, javascript,
    theme::Theme,
    transport::Transport,
};
use forge_core::bootstrap::{PreparedGroup, Registry};
use forge_core::provider::{Factory, InstanceProvider, Singleton};
use forge_template::{
    assembly::{register_renderer, RenderConfig},
    Field, Limits, MethodRegistry, Schema, Value,
};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, error::Error, fmt};

/// Optional sub-path mounting metadata for a declarative page hosted under a
/// non-root prefix (for example `/studio`), with an optional browser
/// `sessionStorage` checkpoint key owned by the Rust model.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MountOptions {
    /// Validated same-origin asset prefix without trailing slash (e.g. `"/studio"`),
    /// or empty string for root-mounted bundles (`/`).
    pub asset_prefix: String,
    /// Optional `sessionStorage` key for opaque Rust-owned checkpoints.
    pub checkpoint_key: Option<String>,
}

impl MountOptions {
    pub fn validate(&self) -> Result<(), &'static str> {
        if !self.asset_prefix.is_empty()
            && (!super::component::is_valid_route(&self.asset_prefix)
                || self.asset_prefix.ends_with('/'))
        {
            return Err("invalid asset mount prefix");
        }
        if let Some(key) = &self.checkpoint_key {
            if key.is_empty()
                || key.len() > 128
                || !key
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
            {
                return Err("invalid checkpoint storage key");
            }
        }
        Ok(())
    }
}

/// Configured build input. WASM is supplied by the caller's explicit build step,
/// not fetched, compiled or executed by registration or this factory.
pub struct AssetConfig {
    pub document: Document,
    pub theme_yaml: String,
    pub transport: Transport,
    pub wasm: Vec<u8>,
}
pub struct AssetFactory {
    config: AssetConfig,
    theme: Theme,
    mount: MountOptions,
}
#[derive(Debug)]
pub enum AssetError {
    Configuration(&'static str),
    Assembly(Box<dyn Error>),
    Template(forge_template::TemplateError),
    StyleDeclarations(serde_yaml_ng::Error),
    Serialization(serde_json::Error),
}
impl fmt::Display for AssetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Configuration(e) => write!(f, "asset configuration: {e}"),
            Self::Assembly(e) => write!(f, "asset assembly: {e}"),
            Self::Template(e) => e.fmt(f),
            Self::StyleDeclarations(e) => write!(f, "stylesheet declarations: {e}"),
            Self::Serialization(e) => e.fmt(f),
        }
    }
}
impl Error for AssetError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Configuration(_) => None,
            Self::Assembly(e) => Some(e.as_ref()),
            Self::Template(e) => Some(e),
            Self::StyleDeclarations(e) => Some(e),
            Self::Serialization(e) => Some(e),
        }
    }
}
/// Stages one cohesive factory without rendering, filesystem I/O or WASM execution.
pub fn register_assets(
    id: impl Into<String>,
    config: AssetConfig,
) -> Result<PreparedGroup<AssetFactory>, AssetError> {
    register_mounted_assets(id, config, MountOptions::default())
}

/// Stages one cohesive factory for a page mounted under [`MountOptions`],
/// without rendering, filesystem I/O or WASM execution.
pub fn register_mounted_assets(
    id: impl Into<String>,
    config: AssetConfig,
    mount: MountOptions,
) -> Result<PreparedGroup<AssetFactory>, AssetError> {
    let theme = validate_page(
        &config.document,
        &config.transport,
        &mount,
        &config.theme_yaml,
    )?;
    if config.wasm.len() < 8
        || config.wasm.len() > 8 * 1024 * 1024
        || config.wasm[..8] != [0, 97, 115, 109, 1, 0, 0, 0]
    {
        return Err(AssetError::Configuration("WASM magic/version/byte limit"));
    }
    let id = id.into();
    PreparedGroup::new(
        id.clone(),
        &[&id],
        &[],
        AssetFactory {
            config,
            theme,
            mount,
        },
    )
    .map_err(|e| AssetError::Assembly(Box::new(e)))
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AssetBundle {
    pub files: BTreeMap<String, Vec<u8>>,
    pub manifest: Vec<u8>,
}
#[derive(Serialize)]
struct Manifest {
    format_version: u16,
    abi_version: u16,
    files: Vec<ManifestFile>,
}
#[derive(Serialize)]
struct ManifestFile {
    path: String,
    sha256: String,
}
fn validate_page(
    document: &Document,
    transport: &Transport,
    mount: &MountOptions,
    theme_yaml: &str,
) -> Result<Theme, AssetError> {
    document.validate().map_err(AssetError::Configuration)?;
    transport.validate().map_err(AssetError::Configuration)?;
    mount.validate().map_err(AssetError::Configuration)?;
    Theme::parse(theme_yaml).map_err(AssetError::Configuration)
}

/// Emit just the mounted HTML, CSS and scripts at host compile time. The native
/// asset build supplies and verifies the compiled WASM independently.
pub fn render_mounted_shell(
    document: &Document,
    theme_yaml: &str,
    transport: &Transport,
    mount: &MountOptions,
) -> Result<BTreeMap<String, Vec<u8>>, AssetError> {
    let theme = validate_page(document, transport, mount, theme_yaml)?;
    render_shell(document, &theme, transport, mount)
}

fn render_shell(
    document: &Document,
    theme: &Theme,
    transport: &Transport,
    mount: &MountOptions,
) -> Result<BTreeMap<String, Vec<u8>>, AssetError> {
    let schema = Schema::Object {
        fields: [
            "html_attrs",
            "asset_prefix",
            "title",
            "subtitle",
            "brand",
            "brand_context",
            "header_actions",
            "content",
            "leave_dialog",
        ]
        .into_iter()
        .map(|k| {
            (
                k.into(),
                Field {
                    schema: Schema::Text,
                    required: true,
                },
            )
        })
        .collect(),
        allow_unknown: false,
    };
    let mut brand = String::new();
    let mut brand_context = String::new();
    let mut header_actions = String::new();
    let mut content = String::new();
    let mut leave_dialog = String::new();
    for c in &document.children {
        let target = match c {
            Component::BrandLink { .. } => &mut brand,
            Component::BrandContext { .. } => &mut brand_context,
            Component::HeaderActions { .. } => &mut header_actions,
            Component::LeaveDialog { .. } => &mut leave_dialog,
            _ => &mut content,
        };
        html::emit(c, target);
    }
    if brand.is_empty() {
        use std::fmt::Write;
        let _ = write!(
            brand,
            "<span class=\"fg-mark\" aria-hidden=\"true\">F</span><h1>{}</h1>",
            html::escape(&document.title)
        );
    }
    let mut html_attrs = String::new();
    if transport.workspace_checkpoint.is_some() {
        html_attrs.push_str(" data-workspace-navigation-cache=\"1\"");
    }
    if !mount.asset_prefix.is_empty() {
        use std::fmt::Write;
        let _ = write!(
            html_attrs,
            " data-worker=\"{}/worker.js\"",
            html::escape(&mount.asset_prefix)
        );
    }
    if let Some(key) = &mount.checkpoint_key {
        use std::fmt::Write;
        let _ = write!(html_attrs, " data-checkpoint-key=\"{}\"", html::escape(key));
    }
    let context = Value::Object(BTreeMap::from([
        ("html_attrs".into(), Value::Text(html_attrs)),
        (
            "asset_prefix".into(),
            Value::Text(mount.asset_prefix.clone()),
        ),
        ("title".into(), Value::Text(document.title.clone())),
        ("subtitle".into(), Value::Text(document.subtitle.clone())),
        ("brand".into(), Value::Text(brand)),
        ("brand_context".into(), Value::Text(brand_context)),
        ("header_actions".into(), Value::Text(header_actions)),
        ("content".into(), Value::Text(content)),
        ("leave_dialog".into(), Value::Text(leave_dialog)),
    ]));
    let html = render_asset("web.document", html::SHELL, schema, &context)?;
    let stylesheet = css::render(theme)?;
    let declaration = serde_json::to_string(transport).map_err(AssetError::Serialization)?;
    let worker = if mount.asset_prefix.is_empty() {
        format!("const CONFIG={declaration};\n{}", javascript::WORKER)
    } else {
        let wasm_path = serde_json::to_string(&format!("{}/app.wasm", mount.asset_prefix))
            .map_err(AssetError::Serialization)?;
        format!(
            "const CONFIG={declaration};\nconst WASM_PATH={wasm_path};\n{}",
            javascript::WORKER
        )
    };
    Ok(BTreeMap::from([
        ("index.html".into(), html.into_bytes()),
        ("style.css".into(), stylesheet.into_bytes()),
        ("main.js".into(), javascript::main_js().into_bytes()),
        ("worker.js".into(), worker.into_bytes()),
    ]))
}

impl Factory<AssetBundle> for AssetFactory {
    type Error = AssetError;
    fn create(&self) -> Result<AssetBundle, AssetError> {
        let mut files = render_shell(
            &self.config.document,
            &self.theme,
            &self.config.transport,
            &self.mount,
        )?;
        files.insert("app.wasm".into(), self.config.wasm.clone());
        let manifest = Manifest {
            format_version: 1,
            abi_version: 19,
            files: files
                .iter()
                .map(|(path, bytes)| ManifestFile {
                    path: path.clone(),
                    sha256: format!("{:x}", Sha256::digest(bytes)),
                })
                .collect(),
        };
        Ok(AssetBundle {
            files,
            manifest: serde_json::to_vec_pretty(&manifest).map_err(AssetError::Serialization)?,
        })
    }
}

pub(super) fn render_asset(
    id: &str,
    source: &'static str,
    schema: Schema,
    context: &Value,
) -> Result<String, AssetError> {
    let group = register_renderer(
        id,
        RenderConfig::Embedded {
            source,
            schema,
            limits: Limits::default(),
        },
        MethodRegistry::new(),
    )
    .map_err(|e| AssetError::Assembly(Box::new(e)))?;
    let frozen = Registry::new()
        .register(group)
        .map_err(|e| AssetError::Assembly(Box::new(e)))?
        .freeze()
        .map_err(|e| AssetError::Assembly(Box::new(e)))?;
    let ((), factory) = frozen.into_factories();
    let provider = Singleton::new(factory.create().map_err(AssetError::Template)?);
    let renderer = provider.acquire().unwrap_or_else(|never| match never {});
    renderer.render(context).map_err(AssetError::Template)
}
