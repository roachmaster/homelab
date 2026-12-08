//! Validated replay import, stepped historical execution and FGR1 archive reads.
use super::{
    asset::{AssetRole, AssetSlotId as Asset, VerifiedManifest},
    level::Loader,
    PlaytestGame,
};
use crate::{
    replay::{Session, TransitionKind, MAX_BYTES, MAX_SEGMENTS, MAX_TICKS, VERSION},
    wire,
};
use std::collections::BTreeMap;
pub(super) struct Import<G: PlaytestGame> {
    session: Session<G::ReplayInput>,
    needs: Vec<Need<G::Level>>,
    manifests: BTreeMap<[u32; 8], VerifiedManifest>,
}

struct Need<L> {
    slot: u32,
    digest: [u32; 8],
    level: Option<L>,
}

use wire::ARCHIVE_READ_SIZE;

/// The WASM instance owns one outstanding archive read. The browser has a
/// borrowed view of its typed request and returns bytes with its generation.
pub(super) struct ArchivePort {
    generation: u32,
    pending: Option<ArchiveRead>,
    wire: [u8; ARCHIVE_READ_SIZE],
}

#[derive(Clone, Copy)]
struct ArchiveRead {
    index: usize,
    asset: Asset,
    digest: [u32; 8],
}

impl ArchivePort {
    pub(super) fn new() -> Self {
        Self {
            generation: 0,
            pending: None,
            wire: [0; ARCHIVE_READ_SIZE],
        }
    }

    pub(super) fn read<G: PlaytestGame>(&mut self, import: &Import<G>) -> u32 {
        if self.pending.is_none() {
            let Some(request) = import.next_read() else {
                return 0;
            };
            let Some(generation) = self.generation.checked_add(1) else {
                return 0;
            };
            self.generation = generation;
            self.pending = Some(request);
            wire::archive_read(
                generation,
                request.asset.id(),
                request.digest,
                &mut self.wire,
            );
        }
        self.wire.as_ptr() as u32
    }

    pub(super) fn accept<G: PlaytestGame>(
        &mut self,
        generation: u32,
        import: &mut Import<G>,
        assets: &mut super::asset::Assets,
    ) -> bool {
        if generation != self.generation {
            return false;
        }
        let Some(request) = self.pending.take() else {
            return false;
        };
        assets
            .take(request.asset)
            .is_some_and(|bytes| import.accept_asset(request.index, request.asset, &bytes))
    }

    pub(super) fn clear(&mut self) {
        self.pending = None;
    }

    pub(super) fn pending(&self) -> bool {
        self.pending.is_some()
    }
}

pub(super) struct Timeline<G> {
    pub room: G,
    segment: usize,
    run: usize,
    remaining: u32,
}

impl<G: PlaytestGame> Import<G> {
    pub(super) fn parse(bytes: &[u8], loader: &Loader<G>) -> Option<Self> {
        if bytes.len() > MAX_BYTES {
            return None;
        }
        let session: Session<G::ReplayInput> = serde_json::from_slice(bytes).ok()?;
        if session.version != VERSION || !session.complete || session.segments.len() > MAX_SEGMENTS
        {
            return None;
        }
        let first = session.segments.first()?;
        if (first.epoch, first.level_slot, &first.manifest_sha256) != (1, 0, &None) {
            return None;
        }

        let mut total_ticks = 0u32;
        let mut needs: Vec<Need<G::Level>> = Vec::new();
        for (index, segment) in session.segments.iter().enumerate() {
            let ticks = segment.inputs.iter().try_fold(0u32, |sum, run| {
                sum.checked_add(run.ticks).filter(|_| run.ticks != 0)
            })?;
            total_ticks = total_ticks.checked_add(ticks)?;
            if ticks != segment.final_tick || total_ticks > MAX_TICKS {
                return None;
            }
            match (&segment.transition, session.segments.get(index + 1)) {
                (Some(transition), Some(next)) => {
                    if transition.incoming_epoch != next.epoch
                        || segment.epoch.checked_add(1) != Some(next.epoch)
                    {
                        return None;
                    }
                    match transition.kind {
                        TransitionKind::Level => {
                            if next.level_slot == segment.level_slot
                                || segment.final_tick.checked_add(1)
                                    != Some(transition.boundary_tick)
                            {
                                return None;
                            }
                            let slot = next.level_slot;
                            let digest = parse_digest(next.manifest_sha256.as_deref()?)?;
                            if Asset::from_wire(slot, G::ASSETS)
                                .and_then(|asset| asset.slot(G::ASSETS))
                                .is_none()
                            {
                                return None;
                            }
                            if !needs
                                .iter()
                                .any(|need| need.slot == slot && need.digest == digest)
                            {
                                needs.push(Need {
                                    slot,
                                    digest,
                                    level: loader.replay_level(slot, digest),
                                });
                            }
                        }
                        TransitionKind::Restart => {
                            if transition.boundary_tick != segment.final_tick
                                || next.level_slot != segment.level_slot
                                || next.manifest_sha256 != segment.manifest_sha256
                            {
                                return None;
                            }
                        }
                    }
                }
                (None, None) => (),
                _ => return None,
            }
        }
        Some(Self {
            session,
            needs,
            manifests: BTreeMap::new(),
        })
    }

    pub(super) fn need_count(&self) -> u32 {
        self.needs.len() as u32
    }

    pub(super) fn missing_slot(&self, index: usize) -> u32 {
        self.needs
            .get(index)
            .filter(|need| need.level.is_none())
            .map_or(0, |need| need.slot)
    }

    pub(super) fn digest_word(&self, index: usize, word: usize) -> u32 {
        self.needs
            .get(index)
            .and_then(|need| need.digest.get(word))
            .copied()
            .unwrap_or(0)
    }

    fn next_read(&self) -> Option<ArchiveRead> {
        let (index, need) = self
            .needs
            .iter()
            .enumerate()
            .find(|(_, need)| need.level.is_none())?;
        let asset = if self.manifests.contains_key(&need.digest) {
            Asset::from_wire(need.slot, G::ASSETS)?
        } else {
            Asset::for_role(AssetRole::Manifest, G::ASSETS)?
        };
        Some(ArchiveRead {
            index,
            asset,
            digest: need.digest,
        })
    }

    pub(super) fn accept_asset(&mut self, index: usize, asset: Asset, bytes: &[u8]) -> bool {
        let Some(need) = self
            .needs
            .get_mut(index)
            .filter(|need| need.level.is_none())
        else {
            return false;
        };
        if Some(asset) == Asset::for_role(AssetRole::Manifest, G::ASSETS) {
            let Some(manifest) = VerifiedManifest::decode(bytes, G::ASSETS)
                .filter(|item| item.words() == need.digest)
            else {
                return false;
            };
            self.manifests.insert(need.digest, manifest);
            return true;
        }
        if asset.slot(G::ASSETS) != Some(need.slot)
            || !self
                .manifests
                .get(&need.digest)
                .is_some_and(|manifest| manifest.contains(asset, bytes))
        {
            return false;
        }
        need.level = G::decode_level(bytes)
            .filter(|(asset, _, _)| asset.slot(G::ASSETS) == Some(need.slot))
            .map(|(_, level, _)| level);
        need.level.is_some()
    }

    pub(super) fn validate(&self) -> Option<Timeline<G>> {
        if self.needs.iter().any(|need| need.level.is_none()) {
            return None;
        }
        let mut timeline = Timeline::new();
        while timeline.step(self)? {}
        Some(timeline)
    }
}

impl<G: PlaytestGame> Timeline<G> {
    pub(super) fn new() -> Self {
        Self {
            room: G::initial(),
            segment: 0,
            run: 0,
            remaining: 0,
        }
    }

    pub(super) fn done(&self, import: &Import<G>) -> bool {
        self.segment + 1 == import.session.segments.len()
            && self.room.tick() == import.session.segments[self.segment].final_tick
    }

    pub(super) fn step(&mut self, import: &Import<G>) -> Option<bool> {
        let segment = import.session.segments.get(self.segment)?;
        if self.room.epoch() != segment.epoch {
            return None;
        }
        if let Some(run) = segment.inputs.get(self.run) {
            if self.remaining == 0 {
                self.remaining = run.ticks;
            }
            if !self.room.replay_tick(run.input.into()) {
                return None;
            }
            self.remaining -= 1;
            if self.remaining == 0 {
                self.run += 1;
            }
            return Some(true);
        }
        let Some(transition) = &segment.transition else {
            return Some(false);
        };
        self.segment += 1;
        self.run = 0;
        match transition.kind {
            TransitionKind::Level => {
                let target = &import.session.segments[self.segment];
                let digest = parse_digest(target.manifest_sha256.as_deref()?)?;
                let level = import
                    .needs
                    .iter()
                    .find(|need| need.slot == target.level_slot && need.digest == digest)?
                    .level
                    .as_ref()?
                    .clone();
                self.room = G::from_level(level, target.epoch, 0);
            }
            TransitionKind::Restart => self.room.restart(),
        }
        Some(true)
    }
}

fn parse_digest(hex: &str) -> Option<[u32; 8]> {
    if hex.len() != 64
        || !hex
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    {
        return None;
    }
    let mut words = [0; 8];
    for (word, offset) in words.iter_mut().zip((0..64).step_by(8)) {
        *word = u32::from_str_radix(&hex[offset..offset + 8], 16)
            .ok()?
            .swap_bytes();
    }
    Some(words)
}

#[cfg(test)]
mod second_game_saga;
