//! Fixed-step room clock advancement, movement, objectives, events, and traces.

use super::model::{
    Action, EffectiveInput, Event, EventKind, PendingEvent, Status, TraceRecord, ERROR_CHANNEL,
    EVENT_CHANNEL, HITCH_CHANNEL, INPUT_CHANNEL, INPUT_PHASE, MAX_TICKS_PER_ADVANCE,
    MICROS_PER_SECOND, PUBLISH_PHASE, SIMULATE_PHASE, SIMULATION_CHANNEL, TICKS_PER_SECOND,
};
use super::state::{Room, RoomCollision};
use crate::entity::{Handle, Position};
use crate::physics::{Contact, Horizontal, MotionInput, Vector, TILE};

impl Room {
    /// Queues a press or release for playback at the next simulation tick.
    pub fn input(&mut self, action: Action, pressed: bool) {
        if self.status != Status::Completed && (action != Action::Jump || self.character.is_some())
        {
            let dropped = self.input.enqueue(action, pressed);
            if dropped != 0 {
                self.input_dropped = self.input_dropped.saturating_add(dropped);
                self.record_trace(INPUT_PHASE, ERROR_CHANNEL, self.level.player.id.0, dropped);
            }
        }
    }

    /// Runs up to four 60 Hz ticks and drops any remaining whole-tick debt,
    /// preserving fractional time. Each tick can move the player one tile.
    pub fn advance(&mut self, elapsed_micros: u32) {
        self.advance_observed(elapsed_micros, |_, _| {});
    }

    /// Advance the fixed clock and report each tick's effective input in order.
    pub fn advance_observed(
        &mut self,
        elapsed_micros: u32,
        mut observe: impl FnMut(u32, EffectiveInput),
    ) {
        self.ticks_run = 0;
        self.ticks_dropped = 0;
        if self.status == Status::Completed {
            return;
        }
        let time = self.tick_fraction + u64::from(elapsed_micros) * TICKS_PER_SECOND;
        let due = time / MICROS_PER_SECOND;
        let ticks = due.min(MAX_TICKS_PER_ADVANCE);
        self.ticks_dropped = (due - ticks) as u32;
        self.tick_fraction = time % MICROS_PER_SECOND;
        for _ in 0..ticks {
            if let Some(input) = self.run_tick() {
                observe(self.tick, input);
            }
            if self.status == Status::Completed || self.tick == u32::MAX {
                break;
            }
        }
        if self.ticks_dropped != 0 {
            self.record_trace(PUBLISH_PHASE, HITCH_CHANNEL, 0, self.ticks_dropped);
        }
    }

    /// Advance exactly one simulation tick outside the wall-clock accumulator.
    pub fn step_one_tick(&mut self) {
        self.step_observed(|_, _| {});
    }

    /// Step exactly once and report the effective input, if the clock advanced.
    pub fn step_observed(&mut self, observe: impl FnOnce(u32, EffectiveInput)) {
        self.ticks_run = 0;
        self.ticks_dropped = 0;
        if let Some(input) = self.run_tick() {
            observe(self.tick, input);
        }
    }

    /// Apply one recorded tick without interpreting device edges or elapsed time.
    /// Reject records that do not match the room's state or simulation mode.
    pub fn replay_tick(&mut self, input: EffectiveInput) -> bool {
        let valid = match input {
            EffectiveInput::Completed => self.status == Status::Completed,
            EffectiveInput::Tile(action) => {
                self.status != Status::Completed
                    && self.character.is_none()
                    && action != Some(Action::Jump)
            }
            EffectiveInput::Platform(_) => {
                self.status != Status::Completed && self.character.is_some()
            }
        };
        let Some(tick) = self.tick.checked_add(1).filter(|_| valid) else {
            return false;
        };
        self.ticks_run = 0;
        self.ticks_dropped = 0;
        self.apply_tick(tick, input);
        true
    }

    /// Drops pending input, held directions, and fractional clock time on focus loss.
    pub fn clear_input(&mut self) {
        self.input.clear();
        self.tick_fraction = 0;
    }

    fn run_tick(&mut self) -> Option<EffectiveInput> {
        let tick = self.tick.checked_add(1)?;
        let input = match (self.status, self.character.is_some()) {
            (Status::Completed, _) => EffectiveInput::Completed,
            (_, true) => EffectiveInput::Platform(self.input.next_motion()),
            (_, false) => EffectiveInput::Tile(self.input.next_step()),
        };
        self.apply_tick(tick, input);
        Some(input)
    }

    fn apply_tick(&mut self, tick: u32, input: EffectiveInput) {
        self.tick = tick;
        self.ticks_run += 1;
        self.table.begin_tick();
        match input {
            EffectiveInput::Completed => (),
            EffectiveInput::Tile(action) => self.run_tile_tick(action),
            EffectiveInput::Platform(motion) => self.run_platform_tick(motion),
        }
    }

    fn run_tile_tick(&mut self, action: Option<Action>) {
        // Input, movement, collisions, animation, then event effects.
        if let Some(action) = action {
            self.replay_complete &= self.trace_mask & (1 << INPUT_CHANNEL) != 0;
            self.record_trace(
                INPUT_PHASE,
                INPUT_CHANNEL,
                self.level.player.id.0,
                action as u32,
            );
        }
        self.move_guard();
        let previous = self.entity(self.player).position;
        let blocked = action.and_then(|action| self.move_player(action));
        let (pickup, objective) = self.update_objective();
        self.animator.advance_tile(
            self.entity(self.player).position != previous,
            self.level.timing,
        );
        for event in [blocked, pickup, objective].into_iter().flatten() {
            self.deliver(event);
        }
        if pickup.is_some() {
            if let Some(key) = self.key.take() {
                self.table.despawn(key);
            }
        }
    }

    fn run_platform_tick(&mut self, input: MotionInput) {
        let horizontal = match input.horizontal {
            Horizontal::Left => Some(Action::Left),
            Horizontal::Right => Some(Action::Right),
            Horizontal::Neutral => None,
        };
        let player_id = self.level.player.id.0;
        for action in [horizontal, input.jump.then_some(Action::Jump)]
            .into_iter()
            .flatten()
        {
            self.replay_complete &= self.trace_mask & (1 << INPUT_CHANNEL) != 0;
            self.record_trace(INPUT_PHASE, INPUT_CHANNEL, player_id, action as u32);
        }

        let grid = RoomCollision {
            level: &self.level,
            closed_exit: (self.status == Status::FindKey).then(|| self.entity(self.exit).position),
        };
        let motion = self
            .character
            .as_mut()
            .expect("platform character")
            .step(&grid, input);
        let position = self.anchor_tile(motion.position);
        let player = self.table.get_mut(self.player).expect("live player");
        player.position = position;
        if let Some(direction) = horizontal {
            player.facing = direction;
        }

        let (pickup, objective) = self.update_objective();
        self.animator.advance(motion, self.level.timing);
        for (kind, contact) in [
            (EventKind::Landed, motion.landed),
            (EventKind::HeadBump, motion.head_bump),
            (EventKind::WallContact, motion.wall_contact),
        ] {
            if let Some(contact) = contact {
                self.deliver_contact(kind, contact);
            }
        }
        for event in [pickup, objective].into_iter().flatten() {
            self.deliver(event);
        }
        if pickup.is_some() {
            if let Some(key) = self.key.take() {
                self.table.despawn(key);
            }
        }
    }

    fn anchor_tile(&self, anchor: Vector) -> Position {
        // Key and exit are tile triggers. Test the player's body center.
        Position {
            x: anchor.x.div_euclid(TILE).clamp(0, self.width() as i32 - 1) as u32,
            y: (anchor.y - TILE * 2 / 5)
                .div_euclid(TILE)
                .clamp(0, self.height() as i32 - 1) as u32,
        }
    }

    fn deliver_contact(&mut self, kind: EventKind, contact: Contact) {
        self.deliver(PendingEvent {
            kind,
            target: self.player,
            position: Position {
                x: contact.tile_x.clamp(0, self.width() as i32 - 1) as u32,
                y: contact.tile_y.clamp(0, self.height() as i32 - 1) as u32,
            },
        });
    }

    fn move_guard(&mut self) {
        let Some(handle) = self.guard else { return };
        let guard = self.entity(handle);
        let patrol = guard.patrol.expect("validated guard patrol");
        if !self.tick.is_multiple_of(patrol.period_ticks) {
            return;
        }
        let player_position = self.entity(self.player).position;
        let direction = match guard.position.x {
            x if x == patrol.first_x => Action::Right,
            x if x == patrol.last_x => Action::Left,
            _ => guard.facing,
        };
        let Some(target) = guard.position.next(direction) else {
            return;
        };
        if target != player_position {
            self.move_entity(handle, target, direction);
        }
    }

    fn move_player(&mut self, action: Action) -> Option<PendingEvent> {
        let target = self.entity(self.player).position.next(action)?;
        if self.level.solid(target)
            || (target == self.entity(self.exit).position && self.status == Status::FindKey)
        {
            return None;
        }
        if let Some(guard) = self.guard {
            if target == self.entity(guard).position {
                return Some(PendingEvent {
                    kind: EventKind::GuardBlocked,
                    target: guard,
                    position: target,
                });
            }
        }
        self.move_entity(self.player, target, action);
        None
    }

    fn move_entity(&mut self, handle: Handle, position: Position, direction: Action) {
        let entity = self.table.get_mut(handle).expect("live movement entity");
        entity.position = position;
        entity.facing = direction;
        let id = entity.id;
        self.record_trace(
            SIMULATE_PHASE,
            SIMULATION_CHANNEL,
            id.0,
            position.x | (position.world_y(self.height()) << 16),
        );
    }

    fn update_objective(&mut self) -> (Option<PendingEvent>, Option<PendingEvent>) {
        let exit_position = self.entity(self.exit).position;
        if let Some(key) = self.key {
            let key_position = self.entity(key).position;
            if self.overlaps_objective(key_position) {
                self.status = Status::ExitUnlocked;
                self.table.get_mut(self.exit).expect("live exit").state = 1;
                return (
                    Some(PendingEvent {
                        kind: EventKind::KeyCollected,
                        target: key,
                        position: key_position,
                    }),
                    Some(PendingEvent {
                        kind: EventKind::ExitUnlocked,
                        target: self.exit,
                        position: exit_position,
                    }),
                );
            }
        } else if self.overlaps_objective(exit_position) {
            self.status = Status::Completed;
            self.clear_input();
            return (
                None,
                Some(PendingEvent {
                    kind: EventKind::Completed,
                    target: self.exit,
                    position: exit_position,
                }),
            );
        }
        (None, None)
    }

    fn overlaps_objective(&self, target: Position) -> bool {
        match self.motion() {
            None => self.entity(self.player).position == target,
            Some(motion) => {
                let (shape, anchor) = crate::queries::tile_collider(target);
                self.level.collider.overlaps(motion.position, shape, anchor)
            }
        }
    }

    pub(super) fn deliver(&mut self, pending: PendingEvent) {
        let Some(entity) = self.table.get(pending.target) else {
            self.stale_events = self.stale_events.saturating_add(1);
            self.record_trace(SIMULATE_PHASE, ERROR_CHANNEL, 0, 1);
            return;
        };
        let target = entity.id.0;
        let kind = pending.kind as u8;
        let y = pending.position.world_y(self.height()) as u16;
        self.events.push(|sequence| Event {
            sequence,
            tick: self.tick,
            target,
            kind,
            x: pending.position.x as u16,
            y,
        });
        self.record_trace(SIMULATE_PHASE, EVENT_CHANNEL, target, u32::from(kind));
    }

    pub(super) fn record_trace(&mut self, phase: u8, channel: u8, target: u16, data: u32) {
        if self.trace_mask & (1 << channel) != 0 {
            self.trace.push(|sequence| TraceRecord {
                sequence,
                tick: self.tick,
                phase,
                channel,
                target,
                data,
            });
        }
    }
}
