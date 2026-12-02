use crate::HostError;
use forge_core::io_client::IoClient;
use forge_core::provider::Factory;
use forge_ide::filesystem::{FsError, FsRequest, FsResponse, NativeFiles};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    io,
    path::{Path, PathBuf},
};
const NAMES: [(&str, &str); 5] = [
    ("index.html", "text/html; charset=utf-8"),
    ("style.css", "text/css; charset=utf-8"),
    ("main.js", "text/javascript; charset=utf-8"),
    ("worker.js", "text/javascript; charset=utf-8"),
    ("app.wasm", "application/wasm"),
];
forge_macros::render_template!(
    "forge-ide-web-host/resources/embedded_assets.yaml",
    "forge-ide-web-host/templates/embedded_assets.tmpl",
    "forge-ide-web-host/resources/embedded_assets.schema.yaml",
);
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    format_version: u16,
    abi_version: u16,
    files: Vec<Asset>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Asset {
    path: String,
    sha256: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CookedManifest {
    version: u16,
    entries: CookedEntries,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CookedEntries {
    #[serde(rename = "room-one")]
    room_one: Option<CookedAsset>,
    #[serde(rename = "traversal-yard")]
    traversal_yard: Option<CookedAsset>,
    #[serde(rename = "scout-atlas")]
    atlas: Option<CookedAsset>,
    #[serde(rename = "scout-atlas-image")]
    image: Option<CookedAsset>,
}

#[derive(Deserialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
enum CookedKind {
    Level,
    Atlas,
    Image,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CookedAsset {
    kind: CookedKind,
    path: String,
    sha256: String,
    dependencies: Vec<String>,
    optional_dependencies: Vec<String>,
}

impl CookedAsset {
    fn validate(
        &self,
        path: &str,
        kind: CookedKind,
        dependencies: &[&str],
        optional: &[&str],
    ) -> Result<(), HostError> {
        if self.path != path
            || self.kind != kind
            || self.dependencies != dependencies
            || self.optional_dependencies != optional
            || self.sha256.len() != 64
            || !self
                .sha256
                .bytes()
                .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
        {
            return Err(HostError::Configuration("cooked asset manifest entry"));
        }
        Ok(())
    }

    fn load(
        &self,
        files: &NativeFiles,
        alternate: Option<&NativeFiles>,
        limit: usize,
    ) -> Result<Vec<u8>, HostError> {
        let primary = read_file(files, &format!("game-assets/{}", self.path), limit)?;
        let bytes = match (primary, alternate) {
            (None, Some(files)) => read_file(files, &self.path, limit)?,
            (primary, _) => primary,
        }
        .ok_or(HostError::Configuration("cooked asset missing"))?;
        if !matches_digest(&bytes, &self.sha256) {
            return Err(HostError::Configuration("cooked asset hash"));
        }
        Ok(bytes)
    }
}

fn read_file(files: &NativeFiles, name: &str, limit: usize) -> Result<Option<Vec<u8>>, HostError> {
    match files.execute(FsRequest::Read {
        path: name.into(),
        max_bytes: limit,
    }) {
        Ok(FsResponse::Read(bytes)) => Ok(Some(bytes)),
        Ok(FsResponse::Listed(_)) => Err(HostError::Assembly),
        Err(FsError::Io { source, .. }) if source.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err(HostError::Configuration("asset regular file")),
    }
}

fn matches_digest(bytes: &[u8], expected: &str) -> bool {
    format!("{:x}", Sha256::digest(bytes)) == expected
}

const JSON_MIME: &str = "application/json";
const GAME_MANIFEST: &str = "game-assets/manifest.json";
const GAME_ROUTE: &str = "playtest/assets/";
const REPLAY_ROUTE: &str = "/playtest/assets/archive/";
const MAX_LEVEL_BYTES: usize = 16 * 1024;
const MAX_ATLAS_BYTES: usize = 1024 * 1024;
const MAX_PNG_BYTES: usize = 8 * 1024 * 1024;

pub(crate) struct Assets {
    files: BTreeMap<String, (&'static str, Vec<u8>)>,
    replay_archive: Option<NativeFiles>,
}

#[derive(Clone)]
pub(crate) struct AssetFactory {
    pub root: PathBuf,
    pub alternate_cooked: Option<PathBuf>,
    pub replay_archive: Option<PathBuf>,
}

impl Factory<Assets> for AssetFactory {
    type Error = HostError;

    fn create(&self) -> Result<Assets, HostError> {
        Assets::load(&self.root, self.alternate_cooked.as_deref())?
            .with_replay_archive(self.replay_archive.as_deref())
    }
}

impl Assets {
    pub fn load(root: &Path, alternate_cooked: Option<&Path>) -> Result<Self, HostError> {
        let files = NativeFiles::open(root).map_err(|_| HostError::Configuration("asset root"))?;
        let read = |name: &str, limit| {
            read_file(&files, name, limit)?.ok_or(HostError::Configuration("asset regular file"))
        };
        let m: Manifest = serde_json::from_slice(&read("manifest.json", 16384)?)
            .map_err(|_| HostError::Configuration("asset manifest"))?;
        if m.format_version != 1 || m.abi_version != 19 || m.files.len() != 5 {
            return Err(HostError::Configuration("asset versions/count"));
        }
        let mut loaded = BTreeMap::new();
        for f in m.files {
            let Some((_, mime)) = NAMES.iter().find(|(n, _)| *n == f.path) else {
                return Err(HostError::Configuration("asset path"));
            };
            let bytes = read(&f.path, 16 * 1024 * 1024)?;
            if !matches_digest(&bytes, &f.sha256) || loaded.insert(f.path, (*mime, bytes)).is_some()
            {
                return Err(HostError::Configuration("asset hash/duplicate"));
            }
        }
        // A game bundle is independent of the required Forge UI assets.
        // A bad sidecar cannot prevent the host's other capabilities starting.
        if let Ok(game) = Self::load_game(&files, alternate_cooked) {
            loaded.extend(game.files);
        }
        Ok(Self {
            files: loaded,
            replay_archive: None,
        })
    }

    fn load_game(files: &NativeFiles, alternate: Option<&Path>) -> Result<Self, HostError> {
        let mut game = Self {
            files: BTreeMap::new(),
            replay_archive: None,
        };
        let Some(bytes) = read_file(files, GAME_MANIFEST, 16_384)? else {
            return Ok(game);
        };
        let manifest: CookedManifest = serde_json::from_slice(&bytes)
            .map_err(|_| HostError::Configuration("cooked asset manifest"))?;
        if manifest.version != 1 {
            return Err(HostError::Configuration("cooked asset version"));
        }
        let CookedEntries {
            room_one,
            traversal_yard,
            atlas,
            image,
        } = manifest.entries;
        if room_one.is_none() && traversal_yard.is_none() {
            return Err(HostError::Configuration("cooked asset levels"));
        }
        let alternate = alternate.and_then(|root| NativeFiles::open(root).ok());
        for (level, path) in [
            (room_one, "levels/room-one.json"),
            (traversal_yard, "levels/traversal-yard.json"),
        ] {
            if let Some(level) = level {
                level.validate(path, CookedKind::Level, &[], &["scout-atlas"])?;
                if let Ok(bytes) = level.load(files, alternate.as_ref(), MAX_LEVEL_BYTES) {
                    game.add_game(path, JSON_MIME, bytes);
                }
            }
        }
        if let Some(atlas) = &atlas {
            atlas.validate(
                "atlas/manifest.json",
                CookedKind::Atlas,
                &["scout-atlas-image"],
                &[],
            )?;
        }
        if let Some(image) = &image {
            image.validate("atlas/sheet.png", CookedKind::Image, &[], &[])?;
        }
        if let (Some(atlas), Some(image)) = (atlas, image) {
            // Expose the visual dependency only as a verified pair. A missing
            // or damaged optional file leaves the primitive renderer usable.
            let atlas_bytes = atlas.load(files, alternate.as_ref(), MAX_ATLAS_BYTES);
            let image_bytes = image.load(files, alternate.as_ref(), MAX_PNG_BYTES);
            if let (Ok(atlas_bytes), Ok(image_bytes)) = (atlas_bytes, image_bytes) {
                game.add_game(&atlas.path, JSON_MIME, atlas_bytes);
                game.add_game(&image.path, "image/png", image_bytes);
            }
        }
        game.add_game("manifest.json", JSON_MIME, bytes);
        Ok(game)
    }

    fn add_game(&mut self, path: &str, mime: &'static str, bytes: Vec<u8>) {
        self.files
            .insert(format!("{GAME_ROUTE}{path}"), (mime, bytes));
    }
    pub fn get(&self, path: &str) -> Option<(&'static str, &[u8])> {
        let name = if path == "/" {
            "index.html"
        } else {
            path.strip_prefix('/')?
        };
        self.files
            .get(name)
            .map(|(mime, b)| (*mime, b.as_slice()))
            .or_else(|| embedded_asset(path))
    }

    pub fn with_replay_archive(mut self, root: Option<&Path>) -> Result<Self, HostError> {
        self.replay_archive = root
            .map(NativeFiles::open)
            .transpose()
            .map_err(|_| HostError::Configuration("cooked replay archive root"))?;
        Ok(self)
    }

    pub fn archived_level(&self, path: &str) -> Option<Vec<u8>> {
        let (digest, name) = path.strip_prefix(REPLAY_ROUTE)?.split_once('/')?;
        if digest.len() != 64
            || !digest
                .bytes()
                .all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f'))
        {
            return None;
        }
        if !matches!(
            name,
            "manifest.json" | "levels/room-one.json" | "levels/traversal-yard.json"
        ) {
            return None;
        }
        if let Some((_, manifest)) = self.files.get(&format!("{GAME_ROUTE}manifest.json")) {
            if matches_digest(manifest, digest) {
                if let Some((_, data)) = self.files.get(&format!("{GAME_ROUTE}{name}")) {
                    return Some(data.clone());
                }
            }
        }
        let root = self.replay_archive.as_ref()?;
        let data = read_file(root, &format!("{digest}/manifest.json"), 16_384).ok()??;
        if !matches_digest(&data, digest) {
            return None;
        }
        let manifest: CookedManifest = serde_json::from_slice(&data).ok()?;
        if manifest.version != 1 {
            return None;
        }
        let entry = match name {
            "manifest.json" => return Some(data),
            "levels/room-one.json" => manifest.entries.room_one?,
            "levels/traversal-yard.json" => manifest.entries.traversal_yard?,
            _ => return None,
        };
        entry
            .validate(name, CookedKind::Level, &[], &["scout-atlas"])
            .ok()?;
        let level = read_file(root, &format!("{digest}/{name}"), MAX_LEVEL_BYTES).ok()??;
        matches_digest(&level, &entry.sha256).then_some(level)
    }
}

#[cfg(test)]
#[path = "assets_test.rs"]
mod tests;
