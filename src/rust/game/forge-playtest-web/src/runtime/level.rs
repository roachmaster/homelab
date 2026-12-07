//! Bounded delivery and tick-boundary activation of cooked level data.
use super::PlaytestGame;
use std::collections::BTreeMap;
const MAX_LEVEL_BYTES: usize = 16 * 1024;
pub(super) const PUBLICATION_SIZE: usize = 48;

struct Request {
    bytes: Vec<u8>,
    digest: [u32; 8],
    received: u8,
    first_word: u32,
}

struct Prepared<G> {
    room: G,
    slot: u32,
    digest: [u32; 8],
    collider: [i32; 4],
    verified: bool,
}

struct RetainedLevel<L> {
    level: L,
    digest: [u32; 8],
}

pub(super) struct Loader<G: PlaytestGame> {
    latest: u32,
    request: Option<Request>,
    requested_slot: Option<u32>,
    prepared: Option<Prepared<G>>,
    replay_levels: BTreeMap<u32, RetainedLevel<G::Level>>,
    active_slot: u32,
    activation_tick: u32,
    active_digest: [u32; 8],
    active_collider: [i32; 4],
}

impl<G: PlaytestGame> Loader<G> {
    pub(super) fn new() -> Self {
        Self {
            latest: 0,
            request: None,
            requested_slot: None,
            prepared: None,
            replay_levels: BTreeMap::new(),
            active_slot: 0,
            activation_tick: 0,
            active_digest: [0; 8],
            active_collider: [0; 4],
        }
    }
    pub(super) fn begin(&mut self, request: u32, first_word: u32) -> bool {
        if request <= self.latest {
            return false;
        }
        self.latest = request;
        self.prepared = None;
        self.requested_slot = None;
        self.request = Some(Request {
            bytes: Vec::new(),
            digest: [0; 8],
            received: 0,
            first_word,
        });
        true
    }

    pub(super) fn request(&mut self, slot: u32) -> u32 {
        let Some(request) = self
            .latest
            .checked_add(1)
            .filter(|_| slot != self.active_slot)
        else {
            return 0;
        };
        self.latest = request;
        self.request = None;
        self.requested_slot = Some(slot);
        self.prepared = None;
        request
    }

    pub(super) fn awaiting(&self, request: u32, slot: u32) -> bool {
        self.requested_slot(request) == Some(slot)
    }

    pub(super) fn requested_slot(&self, request: u32) -> Option<u32> {
        self.requested_slot.filter(|_| self.latest == request)
    }

    pub(super) fn fail(&mut self, request: u32) {
        if self.latest == request {
            self.requested_slot = None;
        }
    }

    pub(super) fn accept(
        &mut self,
        request: u32,
        slot: u32,
        bytes: &[u8],
        digest: [u32; 8],
        active: &G,
    ) -> bool {
        if !self.awaiting(request, slot) {
            return false;
        }
        self.requested_slot = None;
        self.stage(bytes, digest, Some(slot), active)
    }

    pub(super) fn byte(&mut self, request: u32, byte: u32) -> bool {
        let Some(input) = self.request.as_mut().filter(|_| request == self.latest) else {
            return false;
        };
        if input.bytes.len() == MAX_LEVEL_BYTES || byte > u8::MAX as u32 {
            self.request = None;
            return false;
        }
        input.bytes.push(byte as u8);
        true
    }

    pub(super) fn manifest_word(&mut self, request: u32, index: u32, word: u32) -> bool {
        let Some(input) = self.request.as_mut().filter(|_| request == self.latest) else {
            return false;
        };
        if index >= 8
            || (index == 0 && word != input.first_word)
            || input.received & (1 << index) != 0
        {
            self.request = None;
            return false;
        }
        input.received |= 1 << index;
        input.digest[index as usize] = word;
        true
    }

    pub(super) fn prepare(&mut self, request: u32, active: &G) -> bool {
        if request != self.latest {
            return false;
        }
        let Some(input) = self
            .request
            .take()
            .filter(|input| input.received == u8::MAX)
        else {
            return false;
        };
        self.stage(&input.bytes, input.digest, None, active)
    }

    fn stage(&mut self, bytes: &[u8], digest: [u32; 8], expected: Option<u32>, active: &G) -> bool {
        let Some(((asset, level, collider), epoch)) =
            G::decode_level(bytes).zip(active.epoch().checked_add(1))
        else {
            return false;
        };
        let Some(slot) = asset.slot(G::ASSETS) else {
            return false;
        };
        if expected.is_some_and(|expected| expected != slot) {
            return false;
        }
        if expected.is_some() {
            self.replay_levels.insert(
                slot,
                RetainedLevel {
                    level: level.clone(),
                    digest,
                },
            );
        }
        self.prepared = Some(Prepared {
            room: G::from_level(level, epoch, active.trace_state().mask),
            slot,
            digest,
            collider,
            verified: expected.is_some(),
        });
        true
    }

    pub(super) fn activate(
        &mut self,
        active: &mut G,
        before_replace: impl FnOnce(u32, Option<[u32; 8]>, u32),
    ) -> bool {
        let Some(mut ready) = self.prepared.take() else {
            return false;
        };
        before_replace(
            ready.slot,
            ready.verified.then_some(ready.digest),
            ready.room.epoch(),
        );
        self.activation_tick = active.tick().saturating_add(1);
        self.active_slot = ready.slot;
        self.active_digest = ready.digest;
        self.active_collider = ready.collider;
        ready.room.set_trace_mask(active.trace_state().mask);
        *active = ready.room;
        true
    }

    pub(super) fn restart(&mut self) {
        self.request = None;
        self.requested_slot = None;
        self.prepared = None;
        self.activation_tick = 0;
    }

    pub(super) fn active_slot(&self) -> u32 {
        self.active_slot
    }

    pub(super) fn replay_level(&self, slot: u32, digest: [u32; 8]) -> Option<G::Level> {
        let retained = self.replay_levels.get(&slot)?;
        (retained.digest == digest).then(|| retained.level.clone())
    }

    pub(super) fn active_collider(&self, edge: u32) -> i32 {
        self.active_collider
            .get(edge as usize)
            .copied()
            .unwrap_or(0)
    }

    pub(super) fn publication(&self, epoch: u32, bytes: &mut [u8; PUBLICATION_SIZE]) {
        bytes[..4].copy_from_slice(b"FGL1");
        bytes[4..8].copy_from_slice(&epoch.to_le_bytes());
        bytes[8..12].copy_from_slice(&self.activation_tick.to_le_bytes());
        bytes[12..16].copy_from_slice(&self.active_slot.to_le_bytes());
        for (part, word) in bytes[16..].chunks_exact_mut(4).zip(self.active_digest) {
            part.copy_from_slice(&word.to_le_bytes());
        }
    }
}
