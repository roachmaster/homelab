//! Portal's optional Scout mount: verify cooked files, bounded archived reads
//! and the standalone game module before serving their bytes.
use super::native::NativeAssetReader;
use crate::HostError;
use forge_web_host::assets::{matches_digest, AssetReader, Assets as CoreAssets};
use serde::Deserialize;
use std::{collections::BTreeMap, path::Path};

pub(super) const JSON_MIME: &str = "application/json";
const GAME_MANIFEST: &str = "game-assets/manifest.json";
const GAME_ROUTE: &str = "playtest/assets/";
pub(super) const REPLAY_ROUTE: &str = "/playtest/assets/archive/";
const MAX_LEVEL_BYTES: usize = 16 * 1024;
const MAX_ATLAS_BYTES: usize = 1024 * 1024;
const MAX_PNG_BYTES: usize = 8 * 1024 * 1024;

const WASM_FILE: &str = "scout-playtest.wasm";
const WASM_DIGEST_FILE: &str = "scout-playtest.wasm.sha256";
const WASM_LIMIT: usize = 8 * 1024 * 1024;

pub(super) fn mount(inner: &mut CoreAssets, reader: &NativeAssetReader, alternate: Option<&Path>) {
    // A missing or invalid optional file leaves unrelated Portal routes usable.
    if let Ok(game) = load_game(reader, alternate) {
        inner.extend_files(game);
    }
    if let Some(module) = verified_wasm(reader) {
        inner.insert(
            forge_playtest_web::WASM_ROUTE.trim_start_matches('/'),
            "application/wasm",
            module,
        );
    }
}

fn verified_wasm(reader: &impl AssetReader) -> Option<Vec<u8>> {
    let expected = reader.read_file(WASM_DIGEST_FILE, 64).ok()??;
    let digest = std::str::from_utf8(&expected).ok()?;
    let bytes = reader.read_file(WASM_FILE, WASM_LIMIT).ok()??;
    (bytes.starts_with(b"\0asm\x01\0\0\0") && matches_digest(&bytes, digest)).then_some(bytes)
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
    let alternate = alternate.and_then(|root| NativeAssetReader::open(root, "asset root").ok());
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

pub(super) fn archived_level(
    inner: &CoreAssets,
    archive: Option<&NativeAssetReader>,
    path: &str,
) -> Option<Vec<u8>> {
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
    if let Some((_, manifest)) = inner.get_raw(&format!("{GAME_ROUTE}manifest.json")) {
        if matches_digest(manifest, digest) {
            if let Some((_, data)) = inner.get_raw(&format!("{GAME_ROUTE}{name}")) {
                return Some(data.to_vec());
            }
        }
    }
    let root = archive?;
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
