//! Instance state for the playtest C ABI. The browser reads producer-owned
//! buffers and fills bounded uploads. It never supplies memory addresses.
use super::{
    asset::{self, AssetRole, AssetSlotId},
    level, replay, PlaytestGame,
};
use crate::{
    replay as journal,
    wire::{self, collision, POSE_SIZE, SNAPSHOT_SIZE, TRACE_SIZE},
};
use std::cell::RefCell;
struct Playtest<G: PlaytestGame> {
    room: G,
    snapshot: Box<[u8; SNAPSHOT_SIZE]>,
    trace: Box<[u8; TRACE_SIZE]>,
    pose: Box<[u8; POSE_SIZE]>,
    level_publication: Box<[u8; level::PUBLICATION_SIZE]>,
    loader: level::Loader<G>,
    assets: asset::Assets,
    trace_publication: Option<wire::Trace>,
    replay: journal::Session<G::ReplayInput>,
    replay_bytes: Vec<u8>,
    replay_input: Vec<u8>,
    replay_import: Option<replay::Import<G>>,
    replay_archive: replay::ArchivePort,
    replay_result: Option<ReplayView<G>>,
    collision_view: Box<[u8; collision::SIZE]>,
    paused: bool,
}

struct ReplayView<G: PlaytestGame> {
    snapshot: Box<[u8; SNAPSHOT_SIZE]>,
    pose: [u8; POSE_SIZE],
    import: replay::Import<G>,
    timeline: replay::Timeline<G>,
}

impl<G: PlaytestGame> ReplayView<G> {
    fn publish(&mut self) {
        self.timeline.room.publish_snapshot(&mut self.snapshot);
        self.timeline.room.publish_pose(&mut self.pose);
    }
}

impl<G: PlaytestGame> Playtest<G> {
    fn new() -> Self {
        let mut playtest = Self {
            room: G::initial(),
            snapshot: Box::new([0; SNAPSHOT_SIZE]),
            trace: Box::new([0; TRACE_SIZE]),
            pose: Box::new([0; POSE_SIZE]),
            level_publication: Box::new([0; level::PUBLICATION_SIZE]),
            loader: level::Loader::new(),
            assets: asset::Assets::new(G::ASSETS, G::CLIPS),
            trace_publication: None,
            replay: journal::Session::new(1),
            replay_bytes: Vec::new(),
            replay_input: Vec::new(),
            replay_import: None,
            replay_archive: replay::ArchivePort::new(),
            replay_result: None,
            collision_view: Box::new([0; collision::SIZE]),
            paused: false,
        };
        playtest.publish();
        playtest
    }

    fn accept_asset(&mut self, asset: AssetSlotId, request: u32) -> bool {
        let Some(bytes) = self.assets.take(asset) else {
            return false;
        };
        let role = G::ASSETS[usize::from(asset.0)].role;
        if role == AssetRole::Manifest {
            return (request == 0 || self.loader.requested_slot(request).is_some())
                && self.assets.install_manifest(&bytes);
        }
        if let Some(slot) = asset.slot(G::ASSETS) {
            return self.loader.awaiting(request, slot)
                && self.assets.verify(asset, &bytes).is_some_and(|digest| {
                    self.loader
                        .accept(request, slot, &bytes, digest, &self.room)
                });
        }
        if request != 0 || self.assets.verify(asset, &bytes).is_none() {
            return false;
        }
        match role {
            AssetRole::Atlas => self.assets.prepare_atlas(&bytes),
            AssetRole::Image => self.assets.finish_atlas(&bytes),
            _ => false,
        }
    }

    fn activate(&mut self) -> bool {
        let boundary_tick = self.room.tick().saturating_add(1);
        self.loader.activate(&mut self.room, |slot, digest, epoch| {
            self.replay.activate(boundary_tick, epoch, slot, digest);
        })
    }

    fn advance(&mut self, elapsed_micros: u32) {
        if self.paused {
            return;
        }
        if self.room.activation_boundary(elapsed_micros) && self.activate() {
            return;
        }
        self.room.advance_observed(elapsed_micros, |tick, input| {
            self.replay.record(tick, input.into());
        });
    }

    fn step(&mut self) {
        if !self.activate() {
            self.room.step_observed(|tick, input| {
                self.replay.record(tick, input.into());
            });
        }
    }

    fn restart(&mut self) {
        self.loader.restart();
        if let Some(epoch) = self.room.epoch().checked_add(1) {
            self.replay.restart(self.room.tick(), epoch);
            self.room.restart();
        }
    }

    fn set_paused(&mut self, paused: bool) {
        if self.paused != paused {
            self.room.clear_input();
            self.paused = paused;
        }
    }

    fn publish(&mut self) {
        self.room.publish_snapshot(&mut self.snapshot);
        self.room.publish_pose(&mut self.pose);
        self.loader
            .publication(self.room.epoch(), &mut self.level_publication);
        let trace_publication = self.room.trace_state();
        if self.trace_publication != Some(trace_publication) {
            self.room.publish_trace(&mut self.trace);
            self.trace_publication = Some(trace_publication);
        }
    }

    fn reserve_replay(&mut self, length: usize) -> u32 {
        self.replay_input.clear();
        self.replay_import = None;
        self.replay_archive.clear();
        if !(1..=journal::MAX_BYTES).contains(&length)
            || self.replay_input.try_reserve(length).is_err()
        {
            return 0;
        }
        self.replay_input.resize(length, 0);
        self.replay_input.as_mut_ptr() as u32
    }

    fn prepare_replay(&mut self) -> bool {
        let bytes = std::mem::take(&mut self.replay_input);
        self.replay_archive.clear();
        self.replay_import = replay::Import::parse(&bytes, &self.loader);
        self.replay_import.is_some()
    }

    fn finish_replay(&mut self) -> bool {
        if self.replay_import.is_none() && !self.prepare_replay() {
            return false;
        }
        self.replay_archive.clear();
        let import = self.replay_import.take().expect("prepared replay");
        let Some(timeline) = import.validate() else {
            return false;
        };
        let mut result = ReplayView {
            snapshot: Box::new([0; SNAPSHOT_SIZE]),
            pose: [0; POSE_SIZE],
            import,
            timeline,
        };
        result.publish();
        self.replay_result = Some(result);
        true
    }
}

/// Instance-local publication buffers and bounded input ports for one title.
pub struct Host<G: PlaytestGame>(RefCell<Playtest<G>>);

impl<G: PlaytestGame> Default for Host<G> {
    fn default() -> Self {
        Self(RefCell::new(Playtest::new()))
    }
}
impl<G: PlaytestGame> Host<G> {
    fn with<R>(&self, f: impl FnOnce(&RefCell<Playtest<G>>) -> R) -> R {
        f(&self.0)
    }
    fn read(&self, get: impl FnOnce(&Playtest<G>) -> u32) -> u32 {
        self.with(|playtest| playtest.try_borrow().map_or(0, |playtest| get(&playtest)))
    }

    fn update(&self, apply: impl FnOnce(&mut G)) {
        self.update_playtest(|playtest| apply(&mut playtest.room));
    }

    fn update_playtest(&self, apply: impl FnOnce(&mut Playtest<G>)) {
        self.with(|playtest| {
            if let Ok(mut playtest) = playtest.try_borrow_mut() {
                apply(&mut playtest);
                playtest.publish();
            }
        });
    }

    fn deliver(&self, apply: impl FnOnce(&mut Playtest<G>) -> bool) -> u32 {
        self.with(|playtest| {
            playtest
                .try_borrow_mut()
                .map_or(0, |mut playtest| u32::from(apply(&mut playtest)))
        })
    }

    pub fn width(&self) -> u32 {
        self.read(|playtest| playtest.room.width())
    }

    pub fn height(&self) -> u32 {
        self.read(|playtest| playtest.room.height())
    }

    pub fn cell(&self, x: u32, y: u32) -> u32 {
        self.read(|playtest| playtest.room.legacy_cell(x, y))
    }

    pub fn status(&self) -> u32 {
        self.read(|playtest| playtest.room.status())
    }

    pub fn input(&self, action: u32, pressed: u32) {
        if pressed <= 1 {
            self.update(|room| room.set_input(action, pressed == 1));
        }
    }

    pub fn advance(&self, elapsed_micros: u32) {
        self.update_playtest(|state| state.advance(elapsed_micros));
    }

    pub fn clear_input(&self) {
        self.update(G::clear_input);
    }

    pub fn restart(&self) {
        self.update_playtest(Playtest::restart);
    }

    pub fn snapshot(&self) -> u32 {
        self.read(|playtest| playtest.snapshot.as_ptr() as u32)
    }

    pub fn snapshot_len(&self) -> u32 {
        SNAPSHOT_SIZE as u32
    }

    pub fn trace(&self) -> u32 {
        self.read(|playtest| playtest.trace.as_ptr() as u32)
    }

    pub fn trace_len(&self) -> u32 {
        TRACE_SIZE as u32
    }

    pub fn trace_channels(&self, mask: u32) {
        self.update(|room| room.set_trace_mask(mask));
    }

    pub fn step(&self) {
        self.update_playtest(Playtest::step);
    }

    pub fn set_paused(&self, paused: u32) {
        if paused <= 1 {
            self.update_playtest(|state| state.set_paused(paused == 1));
        }
    }

    /// Encode a caller-requested export. Bytes remain valid until the next export.
    pub fn replay(&self) -> u32 {
        self.with(|playtest| {
            playtest.try_borrow_mut().map_or(0, |mut state| {
                state.replay_bytes = serde_json::to_vec(&state.replay).unwrap_or_default();
                if state.replay_bytes.is_empty() {
                    0
                } else {
                    state.replay_bytes.as_ptr() as u32
                }
            })
        })
    }

    pub fn replay_len(&self) -> u32 {
        self.read(|state| state.replay_bytes.len() as u32)
    }

    /// Reserve producer-owned WASM bytes for one complete replay document.
    pub fn replay_reserve(&self, length: u32) -> u32 {
        self.with(|playtest| {
            playtest
                .try_borrow_mut()
                .map_or(0, |mut state| state.reserve_replay(length as usize))
        })
    }

    /// Validate the replay document and prepare its historical asset requests.
    pub fn replay_prepare(&self) -> u32 {
        self.deliver(Playtest::prepare_replay)
    }

    pub fn replay_need_count(&self) -> u32 {
        self.read(|state| {
            state
                .replay_import
                .as_ref()
                .map_or(0, replay::Import::need_count)
        })
    }

    pub fn replay_need_slot(&self, index: u32) -> u32 {
        self.read(|state| {
            state
                .replay_import
                .as_ref()
                .map_or(0, |import| import.missing_slot(index as usize))
        })
    }

    pub fn replay_need_digest(&self, index: u32, word: u32) -> u32 {
        self.read(|state| {
            state.replay_import.as_ref().map_or(0, |import| {
                import.digest_word(index as usize, word as usize)
            })
        })
    }

    /// Verify one acquired archive asset against the prepared replay's digest.
    pub fn replay_asset_accept(&self, index: u32, asset: u32) -> u32 {
        self.deliver(|state| {
            if state.replay_archive.pending() {
                return false;
            }
            let Some(asset) = AssetSlotId::from_wire(asset, G::ASSETS) else {
                return false;
            };
            let Some(bytes) = state.assets.take(asset) else {
                return false;
            };
            state
                .replay_import
                .as_mut()
                .is_some_and(|import| import.accept_asset(index as usize, asset, &bytes))
        })
    }

    /// Publish the next typed archive read with the generation of its completion.
    pub fn replay_archive_read(&self) -> u32 {
        self.with(|playtest| {
            playtest.try_borrow_mut().map_or(0, |mut state| {
                let Playtest {
                    replay_import,
                    replay_archive,
                    ..
                } = &mut *state;
                replay_import
                    .as_ref()
                    .map_or(0, |import| replay_archive.read(import))
            })
        })
    }

    /// Deliver bytes for the one currently issued archive read.
    pub fn replay_archive_accept(&self, generation: u32) -> u32 {
        self.deliver(|state| {
            state.replay_import.as_mut().is_some_and(|import| {
                state
                    .replay_archive
                    .accept(generation, import, &mut state.assets)
            })
        })
    }

    /// Discard a failed/cancelled import without replacing the previous replay.
    pub fn replay_archive_cancel(&self) {
        self.update_playtest(|state| {
            state.replay_archive.clear();
            state.replay_import = None;
        });
    }

    /// Consume the input and publish the replay view only if it validates fully.
    pub fn replay_finish(&self) -> u32 {
        self.deliver(Playtest::finish_replay)
    }

    pub fn replay_restart(&self) -> u32 {
        self.deliver(|state| {
            let Some(view) = &mut state.replay_result else {
                return false;
            };
            view.timeline = replay::Timeline::new();
            view.publish();
            true
        })
    }

    pub fn replay_step(&self, count: u32) -> u32 {
        self.deliver(|state| {
            let Some(view) = &mut state.replay_result else {
                return false;
            };
            let mut advanced = false;
            for _ in 0..count.min(4) {
                if view.timeline.step(&view.import) != Some(true) {
                    break;
                }
                advanced = true;
            }
            if advanced {
                view.publish();
            }
            advanced
        })
    }

    pub fn replay_done(&self) -> u32 {
        self.read(|state| {
            u32::from(
                state
                    .replay_result
                    .as_ref()
                    .is_some_and(|view| view.timeline.done(&view.import)),
            )
        })
    }

    /// Latest successful replay result, in the normal FGS1 snapshot format.
    pub fn replay_snapshot(&self) -> u32 {
        self.read(|state| {
            state
                .replay_result
                .as_ref()
                .map_or(0, |view| view.snapshot.as_ptr() as u32)
        })
    }

    /// Latest successful replay pose, in the normal FGP1 format.
    pub fn replay_pose(&self) -> u32 {
        self.read(|state| {
            state
                .replay_result
                .as_ref()
                .map_or(0, |view| view.pose.as_ptr() as u32)
        })
    }

    pub fn pose_snapshot(&self) -> u32 {
        self.read(|playtest| playtest.pose.as_ptr() as u32)
    }

    pub fn pose_snapshot_len(&self) -> u32 {
        POSE_SIZE as u32
    }

    pub fn collision_snapshot(&self) -> u32 {
        self.with(|playtest| {
            let Ok(mut playtest) = playtest.try_borrow_mut() else {
                return 0;
            };
            let Playtest {
                room,
                collision_view,
                ..
            } = &mut *playtest;
            room.publish_collision(collision_view);
            collision_view.as_ptr() as u32
        })
    }

    pub fn collision_snapshot_len(&self) -> u32 {
        collision::SIZE as u32
    }

    pub fn level_snapshot(&self) -> u32 {
        self.read(|playtest| playtest.level_publication.as_ptr() as u32)
    }

    pub fn level_snapshot_len(&self) -> u32 {
        level::PUBLICATION_SIZE as u32
    }

    pub fn level(&self) -> u32 {
        self.read(|playtest| playtest.loader.active_slot())
    }

    pub fn level_request(&self, slot: u32) -> u32 {
        let Some(slot) =
            AssetSlotId::from_wire(slot, G::ASSETS).and_then(|asset| asset.slot(G::ASSETS))
        else {
            return 0;
        };
        self.with(|playtest| {
            playtest
                .try_borrow_mut()
                .map_or(0, |mut state| state.loader.request(slot))
        })
    }

    /// Publish the next cooked asset requested by a staged level generation.
    pub fn level_read(&self, request: u32) -> u32 {
        self.read(|state| {
            state
                .loader
                .requested_slot(request)
                .and_then(|slot| state.assets.level_read(slot))
                .map_or(0, AssetSlotId::read_code)
        })
    }

    /// Publish the next asset needed for the startup atlas.
    pub fn atlas_read(&self) -> u32 {
        self.read(|state| state.assets.atlas_read().map_or(0, AssetSlotId::read_code))
    }

    pub fn level_fail(&self, request: u32) {
        self.with(|playtest| {
            if let Ok(mut state) = playtest.try_borrow_mut() {
                state.loader.fail(request);
            }
        });
    }

    pub fn level_collider(&self, edge: u32) -> i32 {
        self.read(|state| state.loader.active_collider(edge) as u32) as i32
    }

    pub fn asset_reserve(&self, asset: u32, length: u32) -> u32 {
        let Some(asset) = AssetSlotId::from_wire(asset, G::ASSETS) else {
            return 0;
        };
        self.with(|playtest| {
            playtest
                .try_borrow_mut()
                .map_or(0, |mut state| state.assets.reserve(asset, length as usize))
        })
    }

    pub fn asset_accept(&self, asset: u32, request: u32) -> u32 {
        AssetSlotId::from_wire(asset, G::ASSETS).map_or(0, |asset| {
            self.deliver(|state| state.accept_asset(asset, request))
        })
    }

    pub fn atlas_view(&self) -> u32 {
        self.read(|state| state.assets.atlas_view().as_ptr() as u32)
    }

    pub fn atlas_view_len(&self) -> u32 {
        self.read(|state| state.assets.atlas_view().len() as u32)
    }

    pub fn level_begin(&self, request: u32, manifest_tag: u32) -> u32 {
        self.deliver(|state| state.loader.begin(request, manifest_tag))
    }

    pub fn level_manifest_word(&self, request: u32, index: u32, word: u32) -> u32 {
        self.deliver(|state| state.loader.manifest_word(request, index, word))
    }

    pub fn level_byte(&self, request: u32, byte: u32) -> u32 {
        self.deliver(|state| state.loader.byte(request, byte))
    }

    pub fn level_prepare(&self, request: u32) -> u32 {
        self.deliver(|state| state.loader.prepare(request, &state.room))
    }
}
