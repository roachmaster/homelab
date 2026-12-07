//! Binary collision and ray overlays from the last completed tick.
use super::put;
pub const SIZE: usize = 96 + 256 * 20;
pub struct Contact {
    pub x: i32,
    pub y: i32,
    pub penetration: i32,
    pub normal: u8,
}
pub struct Ray {
    pub origin: [i32; 2],
    pub end: [i32; 2],
    pub distance: i32,
    pub normal: u8,
    pub target: Target,
}
pub enum Target {
    Tile { x: i32, y: i32 },
    Entity(u16),
}
pub fn write(
    epoch: u32,
    tick: u32,
    bodies: impl IntoIterator<Item = (u16, [i32; 4])>,
    grounded: bool,
    contacts: impl IntoIterator<Item = Contact>,
    ray: Option<Ray>,
    bytes: &mut [u8; SIZE],
) {
    bytes.fill(0);
    put(bytes, 0, *b"FGC1");
    put(bytes, 4, epoch.to_le_bytes());
    put(bytes, 8, tick.to_le_bytes());
    let mut count = 0u16;
    for (record, (id, edges)) in bytes[96..].chunks_exact_mut(20).zip(bodies) {
        put(record, 0, id.to_le_bytes());
        for (field, v) in record[4..].chunks_exact_mut(4).zip(edges) {
            field.copy_from_slice(&v.to_le_bytes());
        }
        count += 1;
    }
    put(bytes, 12, count.to_le_bytes());
    bytes[14] = u8::from(grounded);
    for (index, c) in contacts.into_iter().take(3).enumerate() {
        let at = 48 + index * 16;
        put(bytes, at, c.x.to_le_bytes());
        put(bytes, at + 4, c.y.to_le_bytes());
        put(bytes, at + 8, c.penetration.to_le_bytes());
        bytes[at + 12] = c.normal;
        bytes[15] += 1;
    }
    if let Some(ray) = ray {
        for (i, v) in [
            ray.origin[0],
            ray.origin[1],
            ray.end[0],
            ray.end[1],
            ray.distance,
        ]
        .into_iter()
        .enumerate()
        {
            put(bytes, 16 + i * 4, v.to_le_bytes());
        }
        bytes[36] = ray.normal;
        match ray.target {
            Target::Tile { x, y } => {
                bytes[37] = 1;
                put(bytes, 40, x.to_le_bytes());
                put(bytes, 44, y.to_le_bytes());
            }
            Target::Entity(id) => {
                bytes[37] = 2;
                put(bytes, 38, id.to_le_bytes());
            }
        }
    }
}
