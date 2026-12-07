use crate::{
    physics::{RayTarget, Vector, TILE},
    CollisionFilter, CollisionTargets, Room,
};
use forge_playtest_web::{
    wire::{self, collision},
    PlaytestGame,
};

pub(super) fn snapshot(r: &Room, b: &mut [u8; wire::SNAPSHOT_SIZE]) {
    let header = wire::Snapshot {
        width: r.width(),
        height: r.height(),
        input_depth: r.input_depth(),
        epoch: r.epoch(),
        tick: r.tick(),
        interpolation: r.interpolation(),
        status: r.status() as u8,
        ticks_run: r.ticks_run() as u8,
        ticks_dropped: r.ticks_dropped(),
        input_dropped: r.input_dropped(),
        events_dropped: r.events_dropped(),
    };
    let entities = r.entities().map(|e| wire::Entity {
        id: e.id,
        kind: e.kind,
        state: e.state,
        x: e.x,
        y: e.y,
        previous_x: e.previous_x,
        previous_y: e.previous_y,
    });
    let events = r.events().map(|e| wire::Event {
        sequence: e.sequence,
        tick: e.tick,
        target: e.target,
        kind: e.kind,
        x: e.x,
        y: e.y,
    });
    wire::snapshot(header, |x, y| r.cell(x, y) as u8, entities, events, b);
}
pub(super) fn trace(r: &Room, b: &mut [u8; wire::TRACE_SIZE]) {
    let header = r.trace_state();
    wire::trace(
        header,
        r.trace().map(|e| wire::TraceRecord {
            sequence: e.sequence,
            tick: e.tick,
            phase: e.phase,
            channel: e.channel,
            target: e.target,
            data: e.data,
        }),
        b,
    );
}
pub(super) fn pose(r: &Room, b: &mut [u8; wire::POSE_SIZE]) {
    let p = r.pose();
    let contact = r
        .motion()
        .and_then(|m| {
            m.landed
                .or(m.head_bump)
                .or(m.wall_contact)
                .or(m.contacts.ground)
        })
        .map(|c| {
            (
                c.tile_x as i16,
                (r.height() as i32 - 1 - c.tile_y) as i16,
                c.normal as u8,
                c.impact_speed,
            )
        });
    wire::pose(
        wire::Pose {
            epoch: r.epoch(),
            tick: r.tick(),
            entity_id: p.entity_id,
            phase: p.phase as u8,
            left: p.left,
            frame: p.frame,
            grounded: p.grounded,
            contacts: p.contacts,
            contact,
        },
        b,
    );
}
pub(super) fn collision(r: &Room, b: &mut [u8; collision::SIZE]) {
    let filter = CollisionFilter {
        targets: CollisionTargets::AllEntities,
        exclude: None,
    };
    let bodies = r.collision_bodies(filter).map(|(id, c, a)| {
        let [l, t, rt, bt] = c.edges();
        (id, [a.x + l, a.y + t, a.x + rt, a.y + bt])
    });
    let motion = r.motion();
    let contacts = motion
        .iter()
        .flat_map(|m| [m.contacts.ground, m.contacts.head, m.contacts.wall])
        .flatten()
        .map(|c| collision::Contact {
            x: c.tile_x,
            y: c.tile_y,
            penetration: c.penetration,
            normal: c.normal as u8,
        });
    let ray = motion.as_ref().and_then(|m| {
        let origin = Vector {
            x: m.position.x,
            y: m.position.y - TILE / 4,
        };
        let probe = CollisionFilter {
            exclude: Some(r.pose().entity_id),
            ..filter
        };
        r.cast_ray(origin, Vector { x: 0, y: TILE }, probe)
            .map(|hit| collision::Ray {
                origin: [origin.x, origin.y],
                end: [hit.point.x, hit.point.y],
                distance: hit.distance,
                normal: hit.normal as u8,
                target: match hit.target {
                    RayTarget::Tile { x, y } => collision::Target::Tile { x, y },
                    RayTarget::Entity(id) => collision::Target::Entity(id),
                },
            })
    });
    collision::write(
        r.epoch(),
        r.tick(),
        bodies,
        motion.as_ref().is_some_and(|m| m.grounded),
        contacts,
        ray,
        b,
    );
}
