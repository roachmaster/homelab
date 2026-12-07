//! Fixed-capacity storage with stable authored keys and epoch-scoped handles.
const CAPACITY: usize = 256;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Handle {
    epoch: u32,
    generation: u32,
    slot: u8,
}

#[derive(Clone, Copy)]
struct Slot<K, S> {
    generation: u32,
    entry: Option<(K, S)>,
}

#[derive(Debug, Eq, PartialEq)]
pub enum InsertError {
    DuplicateKey,
    Capacity,
}

pub struct EntityTable<K, S> {
    epoch: u32,
    slots: [Slot<K, S>; CAPACITY],
}

impl<K: Eq, S> EntityTable<K, S> {
    pub fn new(epoch: u32) -> Self {
        Self {
            epoch,
            slots: std::array::from_fn(|_| Slot {
                generation: 1,
                entry: None,
            }),
        }
    }

    pub fn insert(&mut self, key: K, state: S) -> Result<Handle, InsertError> {
        if self
            .slots
            .iter()
            .filter_map(|s| s.entry.as_ref())
            .any(|(id, _)| *id == key)
        {
            return Err(InsertError::DuplicateKey);
        }
        let (index, slot) = self
            .slots
            .iter_mut()
            .enumerate()
            .find(|(_, slot)| slot.entry.is_none() && slot.generation != 0)
            .ok_or(InsertError::Capacity)?;
        slot.entry = Some((key, state));
        Ok(Handle {
            epoch: self.epoch,
            generation: slot.generation,
            slot: index as u8,
        })
    }

    pub fn get(&self, handle: Handle) -> Option<&S> {
        let slot = &self.slots[usize::from(handle.slot)];
        if self.epoch != handle.epoch || slot.generation != handle.generation {
            return None;
        }
        slot.entry.as_ref().map(|(_, state)| state)
    }

    pub fn get_mut(&mut self, handle: Handle) -> Option<&mut S> {
        let slot = &mut self.slots[usize::from(handle.slot)];
        if self.epoch != handle.epoch || slot.generation != handle.generation {
            return None;
        }
        slot.entry.as_mut().map(|(_, state)| state)
    }

    pub fn despawn(&mut self, handle: Handle) -> bool {
        if self.get(handle).is_none() {
            return false;
        }
        let slot = &mut self.slots[usize::from(handle.slot)];
        slot.entry = None;
        slot.generation = slot.generation.checked_add(1).unwrap_or(0);
        true
    }

    pub fn live(&self) -> impl Iterator<Item = &S> {
        self.slots
            .iter()
            .filter_map(|s| s.entry.as_ref().map(|(_, state)| state))
    }

    pub fn live_mut(&mut self) -> impl Iterator<Item = &mut S> {
        self.slots
            .iter_mut()
            .filter_map(|s| s.entry.as_mut().map(|(_, state)| state))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reused_slot_and_retired_generation_never_revalidate_old_handles() {
        let mut table = EntityTable::new(1);
        let first = table.insert(1, ()).unwrap();
        assert!(table.despawn(first));
        let next = table.insert(2, ()).unwrap();
        assert_eq!(first.slot, next.slot);
        assert!(table.get(first).is_none());
        assert!(table.despawn(next));
        table.slots[usize::from(first.slot)].generation = u32::MAX;
        let exhausted = table.insert(3, ()).unwrap();
        assert!(table.despawn(exhausted));
        assert_ne!(table.insert(4, ()).unwrap().slot, exhausted.slot);
        assert!(table.get(exhausted).is_none());
    }
}
