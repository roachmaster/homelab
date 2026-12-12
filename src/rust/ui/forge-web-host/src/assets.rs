//! Rooted-FS manifest-verified static asset loading and HTTP/1.1 serving.
//!
//! Static assets are verified at startup against a signed-off SHA-256 manifest
//! and served from immutable in-memory buffers. Filesystem access is expressed
//! over the `forge-clients::fs` rooted-FS surface ([`FsOps`] + [`FsConfig`])
//! through [`RootedFsReader`], while downstream hosts with specialized
//! capability handles (such as `forge-ide`'s `NativeFiles`) can implement
//! [`AssetReader`] and plug directly into [`Assets`].

use crate::http::{Request, Response, RESERVED_PREFIXES};
use forge_clients::fs::{
    FsConfig, FsError, FsOps, FsRequest, FsResponse, FsService, SystemFsClient,
};
use forge_core::provider::Factory;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    error::Error,
    ffi::OsString,
    fmt,
    path::{Component, Path, PathBuf},
    sync::Arc,
};

/// Canonical 5-file generated Forge UI asset bundle whitelist and MIME types.
pub const UI_ASSET_NAMES: [(&str, &str); 5] = [
    ("index.html", "text/html; charset=utf-8"),
    ("style.css", "text/css; charset=utf-8"),
    ("main.js", "text/javascript; charset=utf-8"),
    ("worker.js", "text/javascript; charset=utf-8"),
    ("app.wasm", "application/wasm"),
];

/// Expected `manifest.json` format version for standard Forge UI bundles.
pub const UI_FORMAT_VERSION: u16 = 1;

/// Expected `manifest.json` worker ABI version for standard Forge UI bundles.
pub const UI_ABI_VERSION: u16 = 19;

/// Maximum `manifest.json` payload size read from disk.
pub const MAX_MANIFEST_BYTES: usize = 16_384;

/// Maximum individual UI asset size read from disk (16 MiB).
pub const MAX_UI_ASSET_BYTES: usize = 16 * 1024 * 1024;

/// Typed static asset loading and configuration errors.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AssetError {
    Configuration(&'static str),
    Assembly,
}

impl fmt::Display for AssetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Configuration(msg) => write!(f, "invalid static asset configuration: {msg}"),
            Self::Assembly => f.write_str("static asset assembly failed"),
        }
    }
}

impl Error for AssetError {}

/// Verify that `bytes` matches the expected lowercase hex SHA-256 digest.
pub fn matches_digest(bytes: &[u8], expected: &str) -> bool {
    format!("{:x}", Sha256::digest(bytes)) == expected
}

/// Pluggable read-only rooted file reader for static asset bundles.
///
/// Implementations must constrain reads to an explicitly opened root, reject
/// traversal and symlinks, enforce `max_bytes`, and return `Ok(None)` when a
/// requested relative path does not exist.
pub trait AssetReader: Send + Sync {
    fn read_file(&self, path: &str, max_bytes: usize) -> Result<Option<Vec<u8>>, AssetError>;
}

impl<T: AssetReader + ?Sized> AssetReader for &T {
    fn read_file(&self, path: &str, max_bytes: usize) -> Result<Option<Vec<u8>>, AssetError> {
        (**self).read_file(path, max_bytes)
    }
}

impl<T: AssetReader + ?Sized> AssetReader for Box<T> {
    fn read_file(&self, path: &str, max_bytes: usize) -> Result<Option<Vec<u8>>, AssetError> {
        (**self).read_file(path, max_bytes)
    }
}

impl<T: AssetReader + ?Sized> AssetReader for Arc<T> {
    fn read_file(&self, path: &str, max_bytes: usize) -> Result<Option<Vec<u8>>, AssetError> {
        (**self).read_file(path, max_bytes)
    }
}

/// Rooted read-only [`AssetReader`] backed by `forge-clients::fs` (`FsOps` +
/// [`FsConfig::with_root`]).
///
/// Every relative path component is validated against traversal and checked for
/// symlinks via `FsRequest::IsSymlink` before reading bounded regular files.
#[derive(Clone)]
pub struct RootedFsReader {
    fs: Arc<dyn FsOps>,
    root: PathBuf,
}

impl fmt::Debug for RootedFsReader {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RootedFsReader")
            .field("root", &self.root)
            .finish_non_exhaustive()
    }
}

impl RootedFsReader {
    /// Open and validate an asset root directory on an injected `FsOps` backend.
    pub fn open(fs: Arc<dyn FsOps>, root: impl Into<PathBuf>) -> Result<Self, AssetError> {
        let root = root.into();
        FsConfig::with_root(&root)
            .validate()
            .map_err(|_| AssetError::Configuration("asset root"))?;
        if is_symlink(fs.as_ref(), &root).map_err(|_| AssetError::Configuration("asset root"))? {
            return Err(AssetError::Configuration("asset root"));
        }
        match fs.is_dir(root.clone()) {
            Ok(true) => Ok(Self { fs, root }),
            _ => Err(AssetError::Configuration("asset root")),
        }
    }

    /// Open and validate an asset root directory on the host OS `SystemFsClient`.
    pub fn system(root: impl Into<PathBuf>) -> Result<Self, AssetError> {
        let root = root.into();
        let config = FsConfig::with_root(&root);
        config
            .validate()
            .map_err(|_| AssetError::Configuration("asset root"))?;
        let fs: Arc<dyn FsOps> = Arc::new(FsService::from_io(SystemFsClient::new(config)));
        Self::open(fs, root)
    }

    /// Configured absolute root directory path.
    pub fn root(&self) -> &Path {
        &self.root
    }
}

impl AssetReader for RootedFsReader {
    fn read_file(&self, path: &str, max_bytes: usize) -> Result<Option<Vec<u8>>, AssetError> {
        let parts = relative_components(path)?;
        let (file_name, parents) = parts
            .split_last()
            .ok_or(AssetError::Configuration("asset regular file"))?;
        let mut current = self.root.clone();
        for parent in parents {
            current.push(parent);
            if is_symlink(self.fs.as_ref(), &current)? {
                return Err(AssetError::Configuration("asset regular file"));
            }
            if !self
                .fs
                .exists(current.clone())
                .map_err(|_| AssetError::Configuration("asset regular file"))?
            {
                return Ok(None);
            }
            if !self
                .fs
                .is_dir(current.clone())
                .map_err(|_| AssetError::Configuration("asset regular file"))?
            {
                return Err(AssetError::Configuration("asset regular file"));
            }
        }
        current.push(file_name);
        if is_symlink(self.fs.as_ref(), &current)? {
            return Err(AssetError::Configuration("asset regular file"));
        }
        if !self
            .fs
            .exists(current.clone())
            .map_err(|_| AssetError::Configuration("asset regular file"))?
        {
            return Ok(None);
        }
        if !self
            .fs
            .is_file(current.clone())
            .map_err(|_| AssetError::Configuration("asset regular file"))?
        {
            return Err(AssetError::Configuration("asset regular file"));
        }
        match self.fs.execute(FsRequest::FileLen(current.clone())) {
            Ok(FsResponse::Len(len)) if len <= max_bytes as u64 => {}
            Ok(FsResponse::Len(_)) => return Err(AssetError::Configuration("asset regular file")),
            Ok(_) => return Err(AssetError::Assembly),
            Err(FsError::NotFound(_)) => return Ok(None),
            Err(_) => return Err(AssetError::Configuration("asset regular file")),
        }
        match self.fs.execute(FsRequest::ReadBytes(current)) {
            Ok(FsResponse::Bytes(bytes)) if bytes.len() <= max_bytes => Ok(Some(bytes)),
            Ok(FsResponse::Bytes(_)) => Err(AssetError::Configuration("asset regular file")),
            Ok(_) => Err(AssetError::Assembly),
            Err(FsError::NotFound(_)) => Ok(None),
            Err(_) => Err(AssetError::Configuration("asset regular file")),
        }
    }
}

fn is_symlink(fs: &dyn FsOps, path: &Path) -> Result<bool, AssetError> {
    match fs.execute(FsRequest::IsSymlink(path.to_path_buf())) {
        Ok(FsResponse::Bool(flag)) => Ok(flag),
        Ok(_) => Err(AssetError::Assembly),
        Err(_) => Err(AssetError::Configuration("asset regular file")),
    }
}

fn relative_components(path: &str) -> Result<Vec<OsString>, AssetError> {
    if path.is_empty() || path.contains('\0') {
        return Err(AssetError::Configuration("asset regular file"));
    }
    let mut parts = Vec::new();
    for component in Path::new(path).components() {
        match component {
            Component::Normal(name) => parts.push(name.to_os_string()),
            Component::CurDir
            | Component::ParentDir
            | Component::RootDir
            | Component::Prefix(_) => {
                return Err(AssetError::Configuration("asset regular file"));
            }
        }
    }
    if parts.is_empty() {
        return Err(AssetError::Configuration("asset regular file"));
    }
    Ok(parts)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    format_version: u16,
    abi_version: u16,
    files: Vec<ManifestFile>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ManifestFile {
    path: String,
    sha256: String,
}

/// Verification rules for loading a manifest-checked static UI asset bundle.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BundleSpec {
    pub manifest_path: &'static str,
    pub format_version: u16,
    pub abi_version: u16,
    pub max_manifest_bytes: usize,
    pub max_asset_bytes: usize,
    pub entries: &'static [(&'static str, &'static str)],
    pub index_file: &'static str,
}

impl BundleSpec {
    /// Standard 5-file Forge UI bundle specification (`manifest.json`,
    /// format version 1, ABI version 19).
    pub const fn default_ui() -> Self {
        Self {
            manifest_path: "manifest.json",
            format_version: UI_FORMAT_VERSION,
            abi_version: UI_ABI_VERSION,
            max_manifest_bytes: MAX_MANIFEST_BYTES,
            max_asset_bytes: MAX_UI_ASSET_BYTES,
            entries: &UI_ASSET_NAMES,
            index_file: "index.html",
        }
    }
}

impl Default for BundleSpec {
    fn default() -> Self {
        Self::default_ui()
    }
}

/// Verified immutable static asset table with bounded HTTP/1.1 serving helpers.
#[derive(Clone, Debug)]
pub struct Assets {
    files: BTreeMap<String, (&'static str, Vec<u8>)>,
    index_file: &'static str,
}

impl Assets {
    /// Construct an empty verified asset table backed by `"index.html"` for `"/"`.
    pub fn empty() -> Self {
        Self {
            files: BTreeMap::new(),
            index_file: "index.html",
        }
    }

    /// Load and verify a standard 5-file UI bundle from any [`AssetReader`].
    pub fn load<R: AssetReader + ?Sized>(reader: &R) -> Result<Self, AssetError> {
        Self::load_with_spec(reader, &BundleSpec::default_ui())
    }

    /// Load and verify a static asset bundle described by `spec` from `reader`.
    pub fn load_with_spec<R: AssetReader + ?Sized>(
        reader: &R,
        spec: &BundleSpec,
    ) -> Result<Self, AssetError> {
        let read_required = |name: &str, limit: usize| {
            reader
                .read_file(name, limit)?
                .ok_or(AssetError::Configuration("asset regular file"))
        };
        let manifest_bytes = read_required(spec.manifest_path, spec.max_manifest_bytes)?;
        let manifest: Manifest = serde_json::from_slice(&manifest_bytes)
            .map_err(|_| AssetError::Configuration("asset manifest"))?;
        if manifest.format_version != spec.format_version
            || manifest.abi_version != spec.abi_version
            || manifest.files.len() != spec.entries.len()
        {
            return Err(AssetError::Configuration("asset versions/count"));
        }
        let mut loaded = BTreeMap::new();
        for entry in manifest.files {
            let Some((_, mime)) = spec.entries.iter().find(|(name, _)| *name == entry.path) else {
                return Err(AssetError::Configuration("asset path"));
            };
            let bytes = read_required(&entry.path, spec.max_asset_bytes)?;
            if !matches_digest(&bytes, &entry.sha256)
                || loaded.insert(entry.path, (*mime, bytes)).is_some()
            {
                return Err(AssetError::Configuration("asset hash/duplicate"));
            }
        }
        Ok(Self {
            files: loaded,
            index_file: spec.index_file,
        })
    }

    /// Load a standard 5-file UI bundle over an injected `forge-clients::fs` [`FsOps`].
    pub fn load_from_fs(fs: Arc<dyn FsOps>, root: impl AsRef<Path>) -> Result<Self, AssetError> {
        let reader = RootedFsReader::open(fs, root.as_ref().to_path_buf())?;
        Self::load(&reader)
    }

    /// Load a standard 5-file UI bundle from the host OS filesystem via `SystemFsClient`.
    pub fn load_system(root: impl AsRef<Path>) -> Result<Self, AssetError> {
        let reader = RootedFsReader::system(root.as_ref().to_path_buf())?;
        Self::load(&reader)
    }

    /// Insert a verified asset by relative path (without leading `'/'`).
    pub fn insert(&mut self, relative_path: impl Into<String>, mime: &'static str, bytes: Vec<u8>) {
        self.files.insert(relative_path.into(), (mime, bytes));
    }

    /// Extend the asset table with additional verified `(relative_path, (mime, bytes))` entries.
    pub fn extend_files<I>(&mut self, extra: I)
    where
        I: IntoIterator<Item = (String, (&'static str, Vec<u8>))>,
    {
        self.files.extend(extra);
    }

    /// Lookup an asset by HTTP request path (`"/"` maps to the configured index file).
    pub fn get(&self, path: &str) -> Option<(&'static str, &[u8])> {
        let name = if path == "/" {
            self.index_file
        } else {
            path.strip_prefix('/')?
        };
        self.get_raw(name)
    }

    /// Lookup an asset by relative path (without leading `'/'`).
    pub fn get_raw(&self, relative_path: &str) -> Option<(&'static str, &[u8])> {
        self.files
            .get(relative_path)
            .map(|(mime, bytes)| (*mime, bytes.as_slice()))
    }

    /// Serve a static asset HTTP/1.1 request strictly from loaded verified files.
    pub fn serve_request(&self, request: &Request) -> Response {
        self.serve_request_with(request, |_| None)
    }

    /// Serve a static asset HTTP/1.1 request with a caller-supplied fallback
    /// resolver (for compile-time embedded pages or verified archives).
    ///
    /// Enforces empty body, `/healthz` readiness, `GET`/`HEAD` methods, and
    /// stale document navigation redirects using [`RESERVED_PREFIXES`].
    pub fn serve_request_with(
        &self,
        request: &Request,
        fallback: impl FnOnce(&str) -> Option<(&'static str, Vec<u8>)>,
    ) -> Response {
        if !request.body.is_empty() {
            return Response::error(400, "unexpected_body");
        }
        if request.is_readiness() {
            return Response::readiness_ok();
        }
        let asset = self
            .get(&request.path)
            .map(|(mime, body)| (mime, body.to_vec()))
            .or_else(|| fallback(&request.path));
        if let Some((mime, body)) = asset {
            if request.method != "GET" && request.method != "HEAD" {
                return Response::method_not_allowed("GET, HEAD");
            }
            Response {
                status: 200,
                mime,
                body,
                cookie: None,
                allow: None,
                location: None,
                head: request.method == "HEAD",
            }
        } else if request.is_stale_document_navigation(RESERVED_PREFIXES) {
            Response::redirect("/", request.method == "HEAD")
        } else {
            Response::error(404, "not_found")
        }
    }
}

/// Effect-free repeatable [`Factory`] producing verified [`Assets`] over a
/// `forge-clients::fs` [`FsOps`] backend rooted at `root`.
#[derive(Clone)]
pub struct AssetFactory {
    fs: Arc<dyn FsOps>,
    root: PathBuf,
    spec: BundleSpec,
}

impl fmt::Debug for AssetFactory {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AssetFactory")
            .field("root", &self.root)
            .field("spec", &self.spec)
            .finish_non_exhaustive()
    }
}

impl AssetFactory {
    /// Stage an effect-free factory using the host OS `SystemFsClient` rooted at `root`.
    pub fn system(root: impl Into<PathBuf>) -> Self {
        let root = root.into();
        let fs: Arc<dyn FsOps> = Arc::new(FsService::from_io(SystemFsClient::new(
            FsConfig::with_root(&root),
        )));
        Self::new(fs, root)
    }

    /// Stage an effect-free factory using any injected `forge-clients::fs` `FsOps` backend.
    pub fn new(fs: Arc<dyn FsOps>, root: impl Into<PathBuf>) -> Self {
        Self {
            fs,
            root: root.into(),
            spec: BundleSpec::default_ui(),
        }
    }

    /// Override the bundle manifest specification used during `create()`.
    pub fn with_spec(mut self, spec: BundleSpec) -> Self {
        self.spec = spec;
        self
    }

    /// Configured asset root path.
    pub fn root(&self) -> &Path {
        &self.root
    }
}

impl Factory<Assets> for AssetFactory {
    type Error = AssetError;

    fn create(&self) -> Result<Assets, AssetError> {
        let reader = RootedFsReader::open(Arc::clone(&self.fs), &self.root)?;
        Assets::load_with_spec(&reader, &self.spec)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use forge_clients::fs::MemoryFsClient;
    use forge_core::io_client::IoClient;
    use serde_json::json;

    fn seed_ui_bundle(mem: &MemoryFsClient, root: &Path) {
        let files: Vec<_> = UI_ASSET_NAMES
            .iter()
            .map(|(name, _)| {
                let bytes = format!("asset:{name}").into_bytes();
                let digest = format!("{:x}", Sha256::digest(&bytes));
                mem.seed_file(root.join(name), bytes);
                json!({ "path": name, "sha256": digest })
            })
            .collect();
        let manifest = serde_json::to_vec(&json!({
            "format_version": UI_FORMAT_VERSION,
            "abi_version": UI_ABI_VERSION,
            "files": files,
        }))
        .unwrap();
        mem.seed_file(root.join("manifest.json"), manifest);
    }

    fn req(method: &str, path: &str) -> Request {
        Request {
            method: method.into(),
            path: path.into(),
            headers: BTreeMap::new(),
            body: Vec::new(),
        }
    }

    #[test]
    fn factory_loads_and_verifies_bundle_via_rooted_memory_fs() {
        let mem = MemoryFsClient::new();
        let root = PathBuf::from("/srv/ui-assets");
        seed_ui_bundle(&mem, &root);
        let fs: Arc<dyn FsOps> = Arc::new(FsService::from_io(mem));
        let factory = AssetFactory::new(fs, &root);

        let assets = factory.create().unwrap();
        assert_eq!(
            assets.get("/"),
            Some(("text/html; charset=utf-8", b"asset:index.html".as_slice()))
        );
        assert_eq!(
            assets.get("/app.wasm"),
            Some(("application/wasm", b"asset:app.wasm".as_slice()))
        );
        assert!(assets.get("/manifest.json").is_none());
    }

    #[test]
    fn rejects_tampered_digest_bad_version_and_unknown_path() {
        let mem = MemoryFsClient::new();
        let root = PathBuf::from("/srv/ui-assets");
        seed_ui_bundle(&mem, &root);
        mem.seed_file(root.join("app.wasm"), b"corrupted".to_vec());
        let fs: Arc<dyn FsOps> = Arc::new(FsService::from_io(mem.clone()));
        assert_eq!(
            Assets::load_from_fs(Arc::clone(&fs), &root).unwrap_err(),
            AssetError::Configuration("asset hash/duplicate")
        );

        let bad_ver = serde_json::to_vec(&json!({
            "format_version": 2,
            "abi_version": UI_ABI_VERSION,
            "files": [],
        }))
        .unwrap();
        mem.seed_file(root.join("manifest.json"), bad_ver);
        assert_eq!(
            Assets::load_from_fs(Arc::clone(&fs), &root).unwrap_err(),
            AssetError::Configuration("asset versions/count")
        );

        let unknown_path = serde_json::to_vec(&json!({
            "format_version": UI_FORMAT_VERSION,
            "abi_version": UI_ABI_VERSION,
            "files": [
                { "path": "unexpected.js", "sha256": "0".repeat(64) },
                { "path": "index.html", "sha256": "0".repeat(64) },
                { "path": "style.css", "sha256": "0".repeat(64) },
                { "path": "main.js", "sha256": "0".repeat(64) },
                { "path": "worker.js", "sha256": "0".repeat(64) },
            ],
        }))
        .unwrap();
        mem.seed_file(root.join("manifest.json"), unknown_path);
        assert_eq!(
            Assets::load_from_fs(fs, &root).unwrap_err(),
            AssetError::Configuration("asset path")
        );
    }

    #[test]
    fn rooted_fs_reader_rejects_symlinks_traversal_and_oversized_files() {
        let mem = MemoryFsClient::new();
        let root = PathBuf::from("/srv/ui-assets");
        seed_ui_bundle(&mem, &root);
        mem.execute(FsRequest::SymlinkDir {
            target: PathBuf::from("/etc/passwd"),
            link: root.join("main.js"),
        })
        .unwrap();
        let fs: Arc<dyn FsOps> = Arc::new(FsService::from_io(mem.clone()));
        assert_eq!(
            Assets::load_from_fs(Arc::clone(&fs), &root).unwrap_err(),
            AssetError::Configuration("asset regular file")
        );

        let reader = RootedFsReader::open(Arc::clone(&fs), &root).unwrap();
        assert_eq!(
            reader.read_file("../secret", 1024),
            Err(AssetError::Configuration("asset regular file"))
        );
        assert_eq!(
            reader.read_file("/etc/passwd", 1024),
            Err(AssetError::Configuration("asset regular file"))
        );
        assert_eq!(reader.read_file("missing.txt", 1024), Ok(None));
        assert_eq!(
            reader.read_file("index.html", 4),
            Err(AssetError::Configuration("asset regular file"))
        );

        let sym_root = PathBuf::from("/srv/symlink-root");
        mem.execute(FsRequest::SymlinkDir {
            target: root.clone(),
            link: sym_root.clone(),
        })
        .unwrap();
        assert_eq!(
            RootedFsReader::open(fs, &sym_root).unwrap_err(),
            AssetError::Configuration("asset root")
        );
    }

    #[test]
    fn custom_asset_reader_plugs_into_assets_load() {
        struct MapReader(BTreeMap<String, Vec<u8>>);
        impl AssetReader for MapReader {
            fn read_file(
                &self,
                path: &str,
                max_bytes: usize,
            ) -> Result<Option<Vec<u8>>, AssetError> {
                match self.0.get(path) {
                    Some(bytes) if bytes.len() <= max_bytes => Ok(Some(bytes.clone())),
                    Some(_) => Err(AssetError::Configuration("asset regular file")),
                    None => Ok(None),
                }
            }
        }

        let mut map = BTreeMap::new();
        let files: Vec<_> = UI_ASSET_NAMES
            .iter()
            .map(|(name, _)| {
                let bytes = format!("custom:{name}").into_bytes();
                let digest = format!("{:x}", Sha256::digest(&bytes));
                map.insert((*name).to_owned(), bytes);
                json!({ "path": name, "sha256": digest })
            })
            .collect();
        map.insert(
            "manifest.json".into(),
            serde_json::to_vec(&json!({
                "format_version": UI_FORMAT_VERSION,
                "abi_version": UI_ABI_VERSION,
                "files": files,
            }))
            .unwrap(),
        );

        let assets = Assets::load(&MapReader(map)).unwrap();
        assert_eq!(
            assets.get("/style.css"),
            Some(("text/css; charset=utf-8", b"custom:style.css".as_slice()))
        );
    }

    #[test]
    fn serve_request_enforces_methods_readiness_and_navigation_redirects() {
        let mut assets = Assets::empty();
        assets.insert(
            "index.html",
            "text/html; charset=utf-8",
            b"<h1>ok</h1>".to_vec(),
        );

        let ok = assets.serve_request(&req("GET", "/"));
        assert_eq!(ok.status, 200);
        assert_eq!(ok.body, b"<h1>ok</h1>");
        assert!(!ok.head);

        let head = assets.serve_request(&req("HEAD", "/"));
        assert_eq!(head.status, 200);
        assert!(head.head);

        let post = assets.serve_request(&req("POST", "/"));
        assert_eq!(post.status, 405);
        assert_eq!(post.allow, Some("GET, HEAD"));

        let mut with_body = req("GET", "/");
        with_body.body = b"nope".to_vec();
        assert_eq!(assets.serve_request(&with_body).status, 400);

        let health = assets.serve_request(&req("GET", "/healthz"));
        assert_eq!(health.status, 200);
        assert_eq!(health.body, br#"{"status":"ok"}"#);

        let mut nav = req("GET", "/stale/view");
        nav.headers
            .insert("accept".into(), "text/html,application/xhtml+xml".into());
        let redirect = assets.serve_request(&nav);
        assert_eq!(redirect.status, 302);
        assert_eq!(redirect.location, Some("/"));

        let mut api = req("GET", "/forge/v1/unknown");
        api.headers.insert("accept".into(), "text/html".into());
        assert_eq!(assets.serve_request(&api).status, 404);

        let fallback = assets.serve_request_with(&req("GET", "/extra"), |path| {
            (path == "/extra").then(|| ("text/plain", b"fallback".to_vec()))
        });
        assert_eq!(fallback.status, 200);
        assert_eq!(fallback.body, b"fallback");
    }
}
