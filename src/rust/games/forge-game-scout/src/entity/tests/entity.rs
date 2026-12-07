use crate::entity::table::SpawnError;
use crate::entity::{Descriptor, EntityId, Kind, Patrol, Position, Table};
use crate::Level;

fn descriptor(id: u16) -> Descriptor {
    Descriptor {
        id: EntityId(id),
        kind: Kind::Guard,
        spawn: Position { x: 5, y: 1 },
        patrol: Some(Patrol {
            first_x: 5,
            last_x: 10,
            period_ticks: 12,
        }),
    }
}

#[test]
fn capacity_and_stable_id_validation_leave_live_entities_intact() {
    let mut table = Table::new(1);
    let level = Level::builtin();
    assert_eq!(
        table.spawn(&level, descriptor(0)),
        Err(SpawnError::InvalidId)
    );
    assert_eq!(
        table.spawn(
            &level,
            Descriptor {
                spawn: Position { x: u32::MAX, y: 0 },
                ..descriptor(1)
            }
        ),
        Err(SpawnError::InvalidPosition)
    );
    for id in 1..=256 {
        let handle = table.spawn(&level, descriptor(id)).unwrap();
        assert_eq!(table.get(handle).unwrap().id, EntityId(id));
    }
    assert_eq!(
        table.spawn(&level, descriptor(1)),
        Err(SpawnError::DuplicateId)
    );
    assert_eq!(
        table.spawn(&level, descriptor(257)),
        Err(SpawnError::Capacity)
    );
    assert_eq!(table.views(level.height).count(), 256);
}

#[test]
fn rejects_patrols_that_cross_walls_or_cannot_move() {
    let mut table = Table::new(1);
    let level = Level::builtin();
    let guard = descriptor(1);
    for patrol in [
        Patrol {
            first_x: 4,
            last_x: 10,
            period_ticks: 12,
        },
        Patrol {
            first_x: 5,
            last_x: 10,
            period_ticks: 0,
        },
    ] {
        assert_eq!(
            table.spawn(
                &level,
                Descriptor {
                    patrol: Some(patrol),
                    ..guard
                }
            ),
            Err(SpawnError::InvalidPatrol)
        );
    }
    assert_eq!(table.views(level.height).count(), 0);
}
