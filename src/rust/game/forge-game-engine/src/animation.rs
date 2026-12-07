//! A title supplies its clip durations and playback range for each motion phase.

#[derive(Clone, Copy)]
pub struct ClipTable<'a> {
    durations: &'a [u32],
    first: usize,
    last: usize,
    looping: bool,
}

impl<'a> ClipTable<'a> {
    /// Construct a clip over the inclusive range of a millisecond timing table.
    pub fn new(durations: &'a [u32], first: usize, last: usize, looping: bool) -> Option<Self> {
        if first > last
            || last >= durations.len()
            || !durations[first..=last]
                .iter()
                .all(|d| (1..=60_000).contains(d))
        {
            return None;
        }
        Some(Self {
            durations,
            first,
            last,
            looping,
        })
    }

    pub fn start(self) -> ClipCursor {
        ClipCursor {
            frame: self.first,
            elapsed: 0,
        }
    }

    /// Advance one 60 Hz tick. Keep fractional milliseconds across frame changes.
    pub fn advance(self, cursor: &mut ClipCursor) {
        if !(self.first..=self.last).contains(&cursor.frame) {
            *cursor = self.start();
            return;
        }
        cursor.elapsed += 1000;
        while cursor.elapsed >= self.durations[cursor.frame] * 60 {
            cursor.elapsed -= self.durations[cursor.frame] * 60;
            if cursor.frame < self.last {
                cursor.frame += 1;
            } else if self.looping {
                cursor.frame = self.first;
            } else {
                cursor.elapsed = 0;
                break;
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct ClipCursor {
    frame: usize,
    elapsed: u32,
}

impl ClipCursor {
    pub fn frame(self) -> usize {
        self.frame
    }
}
