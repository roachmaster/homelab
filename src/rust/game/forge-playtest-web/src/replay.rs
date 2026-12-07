//! Versioned, bounded RLE journal. A title supplies its serializable input values.
use serde::{Deserialize, Deserializer, Serialize};
use std::fmt::Write;
pub(crate) const MAX_TICKS: u32 = 36_000;
pub(crate) const MAX_SEGMENTS: usize = 128;
pub const MAX_BYTES: usize = 2 * 1024 * 1024;
pub(crate) const VERSION: u32 = 1;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Session<Input> {
    pub(crate) version: u32,
    pub(crate) complete: bool,
    pub(crate) segments: Vec<Segment<Input>>,
    #[serde(skip)]
    pub(crate) ticks: u32,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Segment<Input> {
    pub(crate) epoch: u32,
    pub(crate) level_slot: u32,
    #[serde(deserialize_with = "explicit_option")]
    pub(crate) manifest_sha256: Option<String>,
    pub(crate) final_tick: u32,
    pub(crate) inputs: Vec<InputRun<Input>>,
    #[serde(deserialize_with = "explicit_option")]
    pub(crate) transition: Option<Transition>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct InputRun<Input> {
    pub(crate) input: Input,
    pub(crate) ticks: u32,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Transition {
    pub(crate) kind: TransitionKind,
    pub(crate) boundary_tick: u32,
    pub(crate) incoming_epoch: u32,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum TransitionKind {
    Level,
    Restart,
}

impl<Input: Copy + Eq> Session<Input> {
    pub fn new(epoch: u32) -> Self {
        Self {
            version: VERSION,
            complete: true,
            segments: vec![Segment::new(epoch, 0, None)],
            ticks: 0,
        }
    }

    pub fn record(&mut self, tick: u32, input: Input) {
        if !self.complete {
            return;
        }
        let segment = self.segments.last_mut().expect("active replay segment");
        if self.ticks == MAX_TICKS || segment.final_tick.checked_add(1) != Some(tick) {
            self.complete = false;
            return;
        }
        if let Some(run) = segment.inputs.last_mut().filter(|run| run.input == input) {
            run.ticks += 1;
        } else {
            segment.inputs.push(InputRun { input, ticks: 1 });
        }
        segment.final_tick = tick;
        self.ticks += 1;
    }

    pub fn activate(&mut self, tick: u32, epoch: u32, slot: u32, digest: Option<[u32; 8]>) {
        let Some(digest) = digest else {
            self.complete = false;
            return;
        };
        if self.complete {
            let mut hex = String::with_capacity(64);
            for byte in digest.into_iter().flat_map(u32::to_le_bytes) {
                write!(hex, "{byte:02x}").expect("hex writes to String");
            }
            self.transition(
                TransitionKind::Level,
                tick,
                Segment::new(epoch, slot, Some(hex)),
            );
        }
    }

    pub fn restart(&mut self, tick: u32, epoch: u32) {
        if self.complete {
            let old = self.segments.last().expect("active replay segment");
            let next = Segment::new(epoch, old.level_slot, old.manifest_sha256.clone());
            self.transition(TransitionKind::Restart, tick, next);
        }
    }

    fn transition(&mut self, kind: TransitionKind, boundary_tick: u32, next: Segment<Input>) {
        if self.segments.len() == MAX_SEGMENTS {
            self.complete = false;
            return;
        }
        let old = self.segments.last_mut().expect("active replay segment");
        old.transition = Some(Transition {
            kind,
            boundary_tick,
            incoming_epoch: next.epoch,
        });
        self.segments.push(next);
    }
}

impl<Input> Segment<Input> {
    fn new(epoch: u32, level_slot: u32, manifest_sha256: Option<String>) -> Self {
        Self {
            epoch,
            level_slot,
            manifest_sha256,
            final_tick: 0,
            inputs: Vec::new(),
            transition: None,
        }
    }
}

fn explicit_option<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    d: D,
) -> Result<Option<T>, D::Error> {
    Option::deserialize(d)
}
