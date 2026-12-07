use super::native::NativeAssetReader;
use crate::HostError;
use forge_core::provider::Factory;
use forge_web_host::{
    assets::{matches_digest, AssetReader, Assets as CoreAssets, UI_ASSET_NAMES},
    http::{Request, Response},
};
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

pub(super) const NAMES: [(&str, &str); 5] = UI_ASSET_NAMES;

forge_macros::render_template!(
    "portal/forge-ide-web-host/resources/embedded_assets.yaml",
    "portal/forge-ide-web-host/templates/embedded_assets.tmpl",
    "portal/forge-ide-web-host/resources/embedded_assets.schema.yaml",
);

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

    fn load<R: AssetReader>(
        &self,
        files: &R,
        alternate: Option<&R>,
        limit: usize,
    ) -> Result<Vec<u8>, HostError> {
        let primary = files.read_file(&format!("game-assets/{}", self.path), limit)?;
        let bytes = match (primary, alternate) {
            (None, Some(files)) => files.read_file(&self.path, limit)?,
            (primary, _) => primary,
        }
        .ok_or(HostError::Configuration("cooked asset missing"))?;
        if !matches_digest(&bytes, &self.sha256) {
            return Err(HostError::Configuration("cooked asset hash"));
        }
        Ok(bytes)
    }
}

pub(super) const JSON_MIME: &str = "application/json";
const GAME_MANIFEST: &str = "game-assets/manifest.json";
const GAME_ROUTE: &str = "playtest/assets/";
pub(super) const REPLAY_ROUTE: &str = "/playtest/assets/archive/";
const MAX_LEVEL_BYTES: usize = 16 * 1024;
const MAX_ATLAS_BYTES: usize = 1024 * 1024;
const MAX_PNG_BYTES: usize = 8 * 1024 * 1024;

pub(crate) struct Assets {
    inner: CoreAssets,
    replay_archive: Option<NativeAssetReader>,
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
        let reader = NativeAssetReader::open(root, "asset root")?;
        let mut inner = CoreAssets::load(&reader)?;
        // A game bundle is independent of the required Forge UI assets.
        // A bad sidecar cannot prevent the host's other capabilities starting.
        if let Ok(game) = Self::load_game(&reader, alternate_cooked) {
            inner.extend_files(game);
        }
        Ok(Self {
            inner,
            replay_archive: None,
        })
    }

    fn load_game(
        files: &NativeAssetReader,
        alternate: Option<&Path>,
    ) -> Result<BTreeMap<String, (&'static str, Vec<u8>)>, HostError> {
        let mut game = BTreeMap::new();
        let Some(bytes) = files.read_file(GAME_MANIFEST, 16_384)? else {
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
        let alternate =
            alternate.and_then(|root| NativeAssetReader::open(root, "asset root").ok());
        let mut add_game = |path: &str, mime: &'static str, data: Vec<u8>| {
            game.insert(format!("{GAME_ROUTE}{path}"), (mime, data));
        };
        for (level, path) in [
            (room_one, "levels/room-one.json"),
            (traversal_yard, "levels/traversal-yard.json"),
        ] {
            if let Some(level) = level {
                level.validate(path, CookedKind::Level, &[], &["scout-atlas"])?;
                if let Ok(bytes) = level.load(files, alternate.as_ref(), MAX_LEVEL_BYTES) {
                    add_game(path, JSON_MIME, bytes);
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
                add_game(&atlas.path, JSON_MIME, atlas_bytes);
                add_game(&image.path, "image/png", image_bytes);
            }
        }
        add_game("manifest.json", JSON_MIME, bytes);
        Ok(game)
    }

    pub fn get(&self, path: &str) -> Option<(&'static str, &[u8])> {
        self.inner.get(path).or_else(|| embedded_asset(path))
    }

    pub fn serve_request(&self, request: &Request) -> Response {
        self.inner.serve_request_with(request, |path| {
            embedded_asset(path)
                .map(|(mime, body)| (mime, body.to_vec()))
                .or_else(|| self.archived_level(path).map(|body| (JSON_MIME, body)))
        })
    }

    pub fn with_replay_archive(mut self, root: Option<&Path>) -> Result<Self, HostError> {
        self.replay_archive = root
            .map(|path| NativeAssetReader::open(path, "cooked replay archive root"))
            .transpose()?;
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
        if let Some((_, manifest)) = self.inner.get_raw(&format!("{GAME_ROUTE}manifest.json")) {
            if matches_digest(manifest, digest) {
                if let Some((_, data)) = self.inner.get_raw(&format!("{GAME_ROUTE}{name}")) {
                    return Some(data.to_vec());
                }
            }
        }
        let root = self.replay_archive.as_ref()?;
        let data = root
            .read_file(&format!("{digest}/manifest.json"), 16_384)
            .ok()??;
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
        let level = root
            .read_file(&format!("{digest}/{name}"), MAX_LEVEL_BYTES)
            .ok()??;
        matches_digest(&level, &entry.sha256).then_some(level)
    }
}
