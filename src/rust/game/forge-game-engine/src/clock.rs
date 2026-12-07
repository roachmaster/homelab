//! Integer wall-time accumulator for a 60 Hz simulation.

const MICROS_PER_SECOND: u64 = 1_000_000;
const TICKS_PER_SECOND: u64 = 60;
const MAX_TICKS_PER_ADVANCE: u64 = 4;

/// Whole ticks available now, and whole ticks discarded by the hitch cap.
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub struct TickBudget {
    pub ticks: u32,
    pub dropped: u32,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct FixedClock {
    fraction: u32,
}

impl FixedClock {
    /// Fractional progress, in millionths of one tick.
    pub fn interpolation(&self) -> u32 {
        self.fraction
    }

    pub fn reaches_tick(&self, elapsed_micros: u32) -> bool {
        self.elapsed(elapsed_micros) >= MICROS_PER_SECOND
    }

    pub fn advance(&mut self, elapsed_micros: u32) -> TickBudget {
        let time = self.elapsed(elapsed_micros);
        let due = time / MICROS_PER_SECOND;
        let ticks = due.min(MAX_TICKS_PER_ADVANCE);
        self.fraction = (time % MICROS_PER_SECOND) as u32;
        TickBudget {
            ticks: ticks as u32,
            dropped: (due - ticks) as u32,
        }
    }

    pub fn clear(&mut self) {
        self.fraction = 0;
    }

    fn elapsed(&self, micros: u32) -> u64 {
        u64::from(self.fraction) + u64::from(micros) * TICKS_PER_SECOND
    }
}

/// A title-defined event observed at a completed tick and tile.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Event<E> {
    pub sequence: u32,
    pub tick: u32,
    pub target: u16,
    pub kind: E,
    pub x: u16,
    pub y: u16,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TraceRecord {
    pub sequence: u32,
    pub tick: u32,
    pub phase: u8,
    pub channel: u8,
    pub target: u16,
    pub data: u32,
}
