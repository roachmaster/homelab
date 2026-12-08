//! Rust admission for cooked bytes delivered by the browser's I/O worker.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub struct AssetSlotId(pub u16);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AssetRole {
    Manifest,
    Level,
    Atlas,
    Image,
}

pub struct AssetBinding {
    pub name: &'static str,
    pub role: AssetRole,
    pub path: &'static str,
    pub dependencies: &'static [&'static str],
    pub optional_dependencies: &'static [&'static str],
    pub limit: usize,
}

impl AssetSlotId {
    pub(super) fn from_wire(value: u32, catalog: &[AssetBinding]) -> Option<Self> {
        let slot = u16::try_from(value).ok()?;
        catalog.get(usize::from(slot)).map(|_| Self(slot))
    }
    pub(super) fn for_role(role: AssetRole, catalog: &[AssetBinding]) -> Option<Self> {
        let index = catalog.iter().position(|entry| entry.role == role)?;
        Some(Self(u16::try_from(index).ok()?))
    }
    pub(super) fn id(self) -> u32 {
        u32::from(self.0)
    }
    pub(super) fn read_code(self) -> u32 {
        self.id() + 1
    }
    pub(super) fn slot(self, catalog: &[AssetBinding]) -> Option<u32> {
        (catalog.get(usize::from(self.0))?.role == AssetRole::Level).then_some(self.id())
    }
}

impl AssetRole {
    fn kind(self) -> Option<&'static str> {
        match self {
            Self::Manifest => None,
            Self::Level => Some("level"),
            Self::Atlas => Some("atlas"),
            Self::Image => Some("image"),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    version: u16,
    entries: BTreeMap<String, Entry>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    kind: String,
    path: String,
    sha256: String,
    dependencies: Vec<String>,
    optional_dependencies: Vec<String>,
}

pub(super) struct VerifiedManifest {
    digest: [u8; 32],
    entries: BTreeMap<AssetSlotId, [u8; 32]>,
}

impl VerifiedManifest {
    pub(super) fn decode(data: &[u8], catalog: &[AssetBinding]) -> Option<Self> {
        let manifest: Manifest = serde_json::from_slice(data).ok()?;
        if manifest.version != 1 || manifest.entries.is_empty() {
            return None;
        }
        let mut entries = BTreeMap::new();
        for (name, entry) in manifest.entries {
            let index = catalog.iter().position(|binding| binding.name == name)?;
            let asset = AssetSlotId(u16::try_from(index).ok()?);
            let binding = &catalog[index];
            let path = binding.path;
            let kind = binding.role.kind()?;
            let required = binding.dependencies;
            let optional = binding.optional_dependencies;
            if entry.path != path
                || entry.kind != kind
                || !entry
                    .dependencies
                    .iter()
                    .map(String::as_str)
                    .eq(required.iter().copied())
                || !entry
                    .optional_dependencies
                    .iter()
                    .map(String::as_str)
                    .eq(optional.iter().copied())
            {
                return None;
            }
            entries.insert(asset, hex_digest(&entry.sha256)?);
        }
        Some(Self {
            digest: Sha256::digest(data).into(),
            entries,
        })
    }

    pub(super) fn contains(&self, asset: AssetSlotId, data: &[u8]) -> bool {
        self.entries
            .get(&asset)
            .is_some_and(|expected| *expected == <[u8; 32]>::from(Sha256::digest(data)))
    }

    pub(super) fn words(&self) -> [u32; 8] {
        std::array::from_fn(|index| {
            let start = index * 4;
            u32::from_le_bytes(
                self.digest[start..start + 4]
                    .try_into()
                    .expect("digest word"),
            )
        })
    }
}

fn hex_digest(value: &str) -> Option<[u8; 32]> {
    let mut digest = [0; 32];
    if value.len() != digest.len() * 2 {
        return None;
    }
    fn digit(byte: u8) -> Option<u8> {
        match byte {
            b'0'..=b'9' => Some(byte - b'0'),
            b'a'..=b'f' => Some(byte - b'a' + 10),
            _ => None,
        }
    }
    for (part, pair) in digest.iter_mut().zip(value.as_bytes().chunks_exact(2)) {
        *part = (digit(pair[0])? << 4) | digit(pair[1])?;
    }
    Some(digest)
}

#[derive(Deserialize)]
struct Atlas {
    version: u16,
    image: String,
    atlas_scale: u32,
    logical_frame_size: [u32; 2],
    frame_size: [u32; 2],
    pivot: [u32; 2],
    clips: BTreeMap<String, Vec<Frame>>,
}

#[derive(Deserialize)]
struct Frame {
    rect: [u32; 4],
}

#[derive(Serialize)]
struct AtlasView {
    dimensions: [u32; 2],
    size: [u32; 2],
    pivot: [u32; 2],
    clips: BTreeMap<&'static str, Vec<[u32; 4]>>,
}

impl Atlas {
    fn view(self, image: &[u8], clips_required: &'static [&'static str]) -> Option<AtlasView> {
        let dimensions = png_dimensions(image)?;
        if self.version != 2
            || self.image != "sheet.png"
            || !(1..=8).contains(&self.atlas_scale)
            || (0..2).any(|axis| {
                !(1..=128).contains(&self.logical_frame_size[axis])
                    || self.frame_size[axis] != self.logical_frame_size[axis] * self.atlas_scale
                    || self.pivot[axis] >= self.logical_frame_size[axis]
            })
        {
            return None;
        }
        let mut clips = BTreeMap::new();
        for &name in clips_required {
            let frames = self.clips.get(name)?;
            if !(1..=512).contains(&frames.len())
                || frames.iter().any(|frame| {
                    let [x, y, width, height] = frame.rect;
                    [width, height] != self.frame_size
                        || x.checked_add(width).is_none_or(|end| end > dimensions[0])
                        || y.checked_add(height).is_none_or(|end| end > dimensions[1])
                })
            {
                return None;
            }
            clips.insert(name, frames.iter().map(|frame| frame.rect).collect());
        }
        Some(AtlasView {
            dimensions,
            size: self.logical_frame_size,
            pivot: self.pivot,
            clips,
        })
    }
}

fn png_dimensions(data: &[u8]) -> Option<[u32; 2]> {
    if data.get(..16)? != b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR" {
        return None;
    }
    let width = u32::from_be_bytes(data.get(16..20)?.try_into().ok()?);
    let height = u32::from_be_bytes(data.get(20..24)?.try_into().ok()?);
    ((1..=4096).contains(&width) && (1..=4096).contains(&height)).then_some([width, height])
}

pub(super) struct Assets {
    catalog: &'static [AssetBinding],
    clips: &'static [&'static str],
    upload: Option<(AssetSlotId, Vec<u8>)>,
    manifest: Option<VerifiedManifest>,
    atlas: Option<Atlas>,
    atlas_view: Vec<u8>,
}

impl Assets {
    pub(super) fn new(catalog: &'static [AssetBinding], clips: &'static [&'static str]) -> Self {
        Self {
            catalog,
            clips,
            upload: None,
            manifest: None,
            atlas: None,
            atlas_view: Vec::new(),
        }
    }
    pub(super) fn level_read(&self, slot: u32) -> Option<AssetSlotId> {
        Some(if self.manifest.is_none() {
            AssetSlotId::for_role(AssetRole::Manifest, self.catalog)?
        } else {
            AssetSlotId::from_wire(slot, self.catalog)?
        })
    }

    pub(super) fn atlas_read(&self) -> Option<AssetSlotId> {
        if self.manifest.is_none() {
            AssetSlotId::for_role(AssetRole::Manifest, self.catalog)
        } else if !self.atlas_view.is_empty() {
            None
        } else if self.atlas.is_some() {
            AssetSlotId::for_role(AssetRole::Image, self.catalog)
        } else {
            AssetSlotId::for_role(AssetRole::Atlas, self.catalog)
        }
    }

    pub(super) fn reserve(&mut self, asset: AssetSlotId, length: usize) -> u32 {
        self.reserve_bytes(asset, length)
            .map_or(0, |bytes| bytes.as_mut_ptr() as u32)
    }

    pub(super) fn reserve_bytes(&mut self, asset: AssetSlotId, length: usize) -> Option<&mut [u8]> {
        self.upload = None;
        if !(1..=self.catalog[usize::from(asset.0)].limit).contains(&length) {
            return None;
        }
        Some(
            self.upload
                .insert((asset, vec![0; length]))
                .1
                .as_mut_slice(),
        )
    }

    pub(super) fn take(&mut self, asset: AssetSlotId) -> Option<Vec<u8>> {
        let (uploaded, bytes) = self.upload.take()?;
        (uploaded == asset).then_some(bytes)
    }

    pub(super) fn install_manifest(&mut self, bytes: &[u8]) -> bool {
        let Some(candidate) = VerifiedManifest::decode(bytes, self.catalog) else {
            return false;
        };
        if let Some(active) = &self.manifest {
            return active.digest == candidate.digest;
        }
        self.manifest = Some(candidate);
        true
    }

    pub(super) fn verify(&self, asset: AssetSlotId, bytes: &[u8]) -> Option<[u32; 8]> {
        let manifest = self.manifest.as_ref()?;
        manifest.contains(asset, bytes).then(|| manifest.words())
    }

    pub(super) fn prepare_atlas(&mut self, bytes: &[u8]) -> bool {
        self.atlas_view.clear();
        self.atlas = serde_json::from_slice(bytes).ok();
        self.atlas.is_some()
    }

    pub(super) fn finish_atlas(&mut self, bytes: &[u8]) -> bool {
        let Some(view) = self
            .atlas
            .take()
            .and_then(|atlas| atlas.view(bytes, self.clips))
        else {
            return false;
        };
        let Ok(encoded) = serde_json::to_vec(&view) else {
            return false;
        };
        self.atlas_view = encoded;
        true
    }

    pub(super) fn atlas_view(&self) -> &[u8] {
        &self.atlas_view
    }
}
