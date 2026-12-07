//! Fixed-layout little-endian records for the playtest browser adapter.
//!
//! Board rows are y-down for tile painting. Entity positions and event tiles
//! are y-up. Entity positions carry eight fractional bits.

const VERSION: u16 = 1;
const SNAPSHOT_HEADER: usize = 32;
const BOARD_CAPACITY: usize = 64 * 64;
const ENTITY_SIZE: usize = 20;
const ENTITY_CAPACITY: usize = 256;
const EVENT_SIZE: usize = 16;
const EVENT_CAPACITY: usize = 64;
const STATS_SIZE: usize = 12;
const ENTITY_OFFSET: usize = SNAPSHOT_HEADER + BOARD_CAPACITY;
const EVENT_OFFSET: usize = ENTITY_OFFSET + ENTITY_SIZE * ENTITY_CAPACITY;
const STATS_OFFSET: usize = EVENT_OFFSET + EVENT_SIZE * EVENT_CAPACITY;
pub const SNAPSHOT_SIZE: usize = STATS_OFFSET + STATS_SIZE;

const TRACE_HEADER: usize = 24;
const TRACE_RECORD_SIZE: usize = 16;
const TRACE_CAPACITY: usize = 512;
pub const TRACE_SIZE: usize = TRACE_HEADER + TRACE_RECORD_SIZE * TRACE_CAPACITY;

#[derive(Clone, Copy)]
pub struct Snapshot {
    pub width: u32,
    pub height: u32,
    pub input_depth: u32,
    pub epoch: u32,
    pub tick: u32,
    pub interpolation: u32,
    pub status: u8,
    pub ticks_run: u8,
    pub ticks_dropped: u32,
    pub input_dropped: u32,
    pub events_dropped: u32,
}

pub struct Entity {
    pub id: u16,
    pub kind: u8,
    pub state: u8,
    pub x: i32,
    pub y: i32,
    pub previous_x: i32,
    pub previous_y: i32,
}
pub struct Event {
    pub sequence: u32,
    pub tick: u32,
    pub target: u16,
    pub kind: u8,
    pub x: u16,
    pub y: u16,
}
#[derive(Clone, Copy, Eq, PartialEq)]
pub struct Trace {
    pub epoch: u32,
    pub latest: u32,
    pub dropped: u32,
    pub mask: u32,
    pub complete: bool,
}
pub struct TraceRecord {
    pub sequence: u32,
    pub tick: u32,
    pub phase: u8,
    pub channel: u8,
    pub target: u16,
    pub data: u32,
}

pub fn snapshot(
    frame: Snapshot,
    cell: impl Fn(u32, u32) -> u8,
    entities: impl IntoIterator<Item = Entity>,
    events: impl IntoIterator<Item = Event>,
    buffer: &mut [u8; SNAPSHOT_SIZE],
) {
    buffer.fill(0);
    let width = frame.width;
    let height = frame.height;
    put(buffer, 0, *b"FGS1");
    put(buffer, 4, VERSION.to_le_bytes());
    put(buffer, 6, (width as u16).to_le_bytes());
    put(buffer, 8, (height as u16).to_le_bytes());
    put(buffer, 14, (frame.input_depth as u16).to_le_bytes());
    put(buffer, 16, frame.epoch.to_le_bytes());
    put(buffer, 20, frame.tick.to_le_bytes());
    put(buffer, 24, frame.interpolation.to_le_bytes());
    buffer[28] = frame.status;
    buffer[29] = frame.ticks_run;

    if (1..=64).contains(&width) && (1..=64).contains(&height) {
        for y in 0..height {
            for x in 0..width {
                let index = (y * width + x) as usize;
                buffer[SNAPSHOT_HEADER + index] = cell(x, y);
            }
        }
    }

    let mut entity_count = 0u16;
    for (record, entity) in buffer[ENTITY_OFFSET..EVENT_OFFSET]
        .chunks_exact_mut(ENTITY_SIZE)
        .zip(entities)
    {
        put(record, 0, entity.id.to_le_bytes());
        record[2] = entity.kind;
        record[3] = entity.state;
        put(record, 4, entity.x.to_le_bytes());
        put(record, 8, entity.y.to_le_bytes());
        put(record, 12, entity.previous_x.to_le_bytes());
        put(record, 16, entity.previous_y.to_le_bytes());
        entity_count += 1;
    }
    put(buffer, 10, entity_count.to_le_bytes());

    let mut event_count = 0u16;
    for (record, event) in buffer[EVENT_OFFSET..STATS_OFFSET]
        .chunks_exact_mut(EVENT_SIZE)
        .zip(events)
    {
        put(record, 0, event.sequence.to_le_bytes());
        put(record, 4, event.tick.to_le_bytes());
        put(record, 8, event.target.to_le_bytes());
        record[10] = event.kind;
        put(record, 12, event.x.to_le_bytes());
        put(record, 14, event.y.to_le_bytes());
        event_count += 1;
    }
    put(buffer, 12, event_count.to_le_bytes());
    put(buffer, STATS_OFFSET, frame.ticks_dropped.to_le_bytes());
    put(buffer, STATS_OFFSET + 4, frame.input_dropped.to_le_bytes());
    put(buffer, STATS_OFFSET + 8, frame.events_dropped.to_le_bytes());
}

pub fn trace(
    frame: Trace,
    records: impl IntoIterator<Item = TraceRecord>,
    buffer: &mut [u8; TRACE_SIZE],
) {
    buffer.fill(0);
    put(buffer, 0, *b"FGT1");
    put(buffer, 4, VERSION.to_le_bytes());
    put(buffer, 8, frame.epoch.to_le_bytes());
    put(buffer, 12, frame.latest.to_le_bytes());
    put(buffer, 16, frame.dropped.to_le_bytes());
    put(buffer, 20, frame.mask.to_le_bytes());
    // The mask occupies three bytes. The high byte carries replay flags.
    buffer[23] = u8::from(frame.complete);

    let mut count = 0u16;
    for (record, entry) in buffer[TRACE_HEADER..]
        .chunks_exact_mut(TRACE_RECORD_SIZE)
        .zip(records)
    {
        put(record, 0, entry.sequence.to_le_bytes());
        put(record, 4, entry.tick.to_le_bytes());
        record[8] = entry.phase;
        record[9] = entry.channel;
        put(record, 10, entry.target.to_le_bytes());
        put(record, 12, entry.data.to_le_bytes());
        count += 1;
    }
    put(buffer, 6, count.to_le_bytes());
}

fn put<const N: usize>(bytes: &mut [u8], offset: usize, value: [u8; N]) {
    bytes[offset..offset + N].copy_from_slice(&value);
}

pub const POSE_SIZE: usize = 32;
pub struct Pose {
    pub epoch: u32,
    pub tick: u32,
    pub entity_id: u16,
    pub phase: u8,
    pub left: bool,
    pub frame: u32,
    pub grounded: bool,
    pub contacts: u8,
    pub contact: Option<(i16, i16, u8, i32)>,
}
pub fn pose(data: Pose, buffer: &mut [u8; POSE_SIZE]) {
    buffer.fill(0);
    put(buffer, 0, *b"FGP1");
    put(buffer, 4, data.epoch.to_le_bytes());
    put(buffer, 8, data.tick.to_le_bytes());
    put(buffer, 12, data.entity_id.to_le_bytes());
    buffer[14] = data.phase;
    buffer[15] = u8::from(data.left);
    put(buffer, 16, data.frame.to_le_bytes());
    buffer[20] = u8::from(data.grounded);
    buffer[21] = data.contacts;
    if let Some((x, y, normal, impact)) = data.contact {
        put(buffer, 22, x.to_le_bytes());
        put(buffer, 24, y.to_le_bytes());
        buffer[26] = normal;
        put(buffer, 28, impact.to_le_bytes());
    }
}
pub const ARCHIVE_READ_SIZE: usize = 44;
pub fn archive_read(
    generation: u32,
    asset: u32,
    digest: [u32; 8],
    buffer: &mut [u8; ARCHIVE_READ_SIZE],
) {
    put(buffer, 0, *b"FGR1");
    put(buffer, 4, generation.to_le_bytes());
    put(buffer, 8, asset.to_le_bytes());
    for (bytes, word) in buffer[12..].chunks_exact_mut(4).zip(digest) {
        bytes.copy_from_slice(&word.to_le_bytes());
    }
}

pub mod collision;
