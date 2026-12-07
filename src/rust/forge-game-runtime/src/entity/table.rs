//! Epoch-scoped, generational slot table for live room entities.

use super::model::{Descriptor, Entity, EntityView, Kind};
use crate::Level;

const CAPACITY: usize = 256;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Handle {
    epoch: u32,
    generation: u32,
    pub(super) slot: u8,
}

#[derive(Clone, Copy)]
pub(super) struct Slot {
    pub(super) generation: u32,
    entity: Option<Entity>,
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) enum SpawnError {
    InvalidPosition,
    InvalidId,
    InvalidPatrol,
    DuplicateId,
    Capacity,
}

pub(crate) struct Table {
    epoch: u32,
    pub(super) slots: [Slot; CAPACITY],
}

impl Table {
    pub(crate) fn new(epoch: u32) -> Self {
        Self {
            epoch,
            slots: [Slot {
                generation: 1,
                entity: None,
            }; CAPACITY],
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
        if self
            .slots
            .iter()
            .filter_map(|slot| slot.entity)
            .any(|entity| entity.id == descriptor.id)
        {
            return Err(SpawnError::DuplicateId);
        }
        let (index, slot) = self
            .slots
            .iter_mut()
            .enumerate()
            .find(|(_, slot)| slot.entity.is_none() && slot.generation != 0)
            .ok_or(SpawnError::Capacity)?;
        slot.entity = Some(Entity::new(descriptor));
        Ok(Handle {
            epoch: self.epoch,
            generation: slot.generation,
            slot: index as u8,
        })
    }

    pub(crate) fn get(&self, handle: Handle) -> Option<&Entity> {
        let slot = &self.slots[usize::from(handle.slot)];
        if self.epoch == handle.epoch && slot.generation == handle.generation {
            slot.entity.as_ref()
        } else {
            None
        }
    }

    pub(crate) fn get_mut(&mut self, handle: Handle) -> Option<&mut Entity> {
        let slot = &mut self.slots[usize::from(handle.slot)];
        if self.epoch == handle.epoch && slot.generation == handle.generation {
            slot.entity.as_mut()
        } else {
            None
        }
    }

    pub(crate) fn despawn(&mut self, handle: Handle) -> bool {
        if self.get(handle).is_none() {
            return false;
        }
        let slot = &mut self.slots[usize::from(handle.slot)];
        slot.entity = None;
        // Retire exhausted slots for the remainder of the epoch.
        slot.generation = slot.generation.checked_add(1).unwrap_or(0);
        true
    }

    pub(crate) fn begin_tick(&mut self) {
        for entity in self
            .slots
            .iter_mut()
            .filter_map(|slot| slot.entity.as_mut())
        {
            entity.begin_tick();
        }
    }

    pub(crate) fn live(&self) -> impl Iterator<Item = &Entity> {
        self.slots.iter().filter_map(|slot| slot.entity.as_ref())
    }

    pub(crate) fn views(&self, height: u32) -> impl Iterator<Item = EntityView> + '_ {
        self.live().map(move |entity| entity.view(height))
    }
}
