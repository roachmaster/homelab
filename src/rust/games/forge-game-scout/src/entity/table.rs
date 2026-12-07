//! Epoch-scoped, generational slot table for live room entities.

use super::model::{Descriptor, Entity, EntityView, Kind};
use crate::Level;

pub(crate) use forge_game_engine::entity::Handle;
use forge_game_engine::entity::{EntityTable, InsertError};

#[derive(Debug, Eq, PartialEq)]
pub(crate) enum SpawnError {
    InvalidPosition,
    InvalidId,
    InvalidPatrol,
    DuplicateId,
    Capacity,
}

pub(crate) struct Table {
    entities: EntityTable<super::EntityId, Entity>,
}

impl Table {
    pub(crate) fn new(epoch: u32) -> Self {
        Self {
            entities: EntityTable::new(epoch),
        }
    }

    pub(crate) fn spawn(
        &mut self,
        level: &Level,
        descriptor: Descriptor,
    ) -> Result<Handle, SpawnError> {
        if level.solid(descriptor.spawn) {
            return Err(SpawnError::InvalidPosition);
        }
        if descriptor.id.0 == 0 {
            return Err(SpawnError::InvalidId);
        }
        if matches!(descriptor.kind, Kind::Guard) != descriptor.patrol.is_some()
            || descriptor
                .patrol
                .is_some_and(|patrol| !patrol.is_valid_for(level, descriptor.spawn))
        {
            return Err(SpawnError::InvalidPatrol);
        }
        self.entities
            .insert(descriptor.id, Entity::new(descriptor))
            .map_err(|error| match error {
                InsertError::DuplicateKey => SpawnError::DuplicateId,
                InsertError::Capacity => SpawnError::Capacity,
            })
    }

    pub(crate) fn get(&self, handle: Handle) -> Option<&Entity> {
        self.entities.get(handle)
    }

    pub(crate) fn get_mut(&mut self, handle: Handle) -> Option<&mut Entity> {
        self.entities.get_mut(handle)
    }

    pub(crate) fn despawn(&mut self, handle: Handle) -> bool {
        self.entities.despawn(handle)
    }

    pub(crate) fn begin_tick(&mut self) {
        for entity in self.entities.live_mut() {
            entity.begin_tick();
        }
    }

    pub(crate) fn live(&self) -> impl Iterator<Item = &Entity> {
        self.entities.live()
    }

    pub(crate) fn views(&self, height: u32) -> impl Iterator<Item = EntityView> + '_ {
        self.live().map(move |entity| entity.view(height))
    }
}
