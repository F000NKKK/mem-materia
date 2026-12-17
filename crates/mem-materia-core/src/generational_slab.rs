use alloc::vec::Vec;
use core::num::NonZeroU64;

use crate::PoolError;

/// A compact key for an occupied slot of one [GenerationalSlab].
///
/// Copying a key does not retain the value. The key is local to the slab
/// instance that produced it; it does not identify a slab.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct SlotKey(NonZeroU64);

impl SlotKey {
    #[inline]
    fn new(index: u32, generation: u32) -> Self {
        let bits = (u64::from(generation) << 32) | u64::from(index);
        Self(NonZeroU64::new(bits).expect("live generations start at one"))
    }

    /// The physical slot index. An index alone cannot validate a key.
    #[inline]
    pub fn index(self) -> usize {
        self.0.get() as u32 as usize
    }

    #[inline]
    fn generation(self) -> u32 {
        (self.0.get() >> 32) as u32
    }
}

enum Occupancy<T> {
    Vacant(Option<u32>),
    Occupied(T),
}

struct Slot<T> {
    generation: u32,
    occupancy: Occupancy<T>,
}

/// Single-owner typed storage with reusable slots and stale-key rejection.
///
/// Keys survive growth, but borrows cannot outlive a mutation. Getting a
/// value, removing it or reusing a vacant slot does not allocate. The slab
/// grows fallibly when no reusable slot is available; freed entries retain
/// their slots. A slot in its final generation is retired on removal rather
/// than wrapping. Synchronization and admission budgets are the caller's
/// responsibility.
pub struct GenerationalSlab<T> {
    slots: Vec<Slot<T>>,
    free: Option<u32>,
    len: usize,
}

impl<T> GenerationalSlab<T> {
    /// Creates an empty slab without allocating.
    pub const fn new() -> Self {
        Self {
            slots: Vec::new(),
            free: None,
            len: 0,
        }
    }

    /// Number of occupied slots.
    pub fn len(&self) -> usize {
        self.len
    }

    /// Returns whether there are no occupied slots.
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Inserts a value, returning the original on allocation or index failure.
    #[inline]
    pub fn try_insert(&mut self, value: T) -> Result<SlotKey, (PoolError, T)> {
        match self.prepare_slot() {
            Ok(key) => Ok(self.put(key, value)),
            Err(error) => Err((error, value)),
        }
    }

    #[inline]
    fn prepare_slot(&mut self) -> Result<SlotKey, PoolError> {
        if let Some(index) = self.free {
            return Ok(SlotKey::new(
                index,
                self.slots[index as usize].generation + 1,
            ));
        }
        let index = u32::try_from(self.slots.len()).map_err(|_| PoolError::Exhausted)?;
        self.slots
            .try_reserve(1)
            .map_err(|_| PoolError::Allocation)?;
        Ok(SlotKey::new(index, 1))
    }

    #[inline]
    fn put(&mut self, key: SlotKey, value: T) -> SlotKey {
        if self.free.is_some() {
            let slot = &mut self.slots[key.index()];
            let Occupancy::Vacant(next) = slot.occupancy else {
                unreachable!("only vacant slots are on the free list");
            };
            self.free = next;
            slot.generation = key.generation();
            slot.occupancy = Occupancy::Occupied(value);
        } else {
            self.slots.push(Slot {
                generation: key.generation(),
                occupancy: Occupancy::Occupied(value),
            });
        }
        self.len += 1;
        key
    }

    /// Whether this key refers to a currently occupied slot.
    #[inline]
    pub fn contains(&self, key: SlotKey) -> bool {
        self.get(key).is_some()
    }

    /// Borrows a live value; stale or removed keys return None.
    #[inline]
    pub fn get(&self, key: SlotKey) -> Option<&T> {
        let slot = self.slots.get(key.index())?;
        match &slot.occupancy {
            Occupancy::Occupied(value) if slot.generation == key.generation() => Some(value),
            _ => None,
        }
    }

    /// Mutably borrows a live value; stale or removed keys return None.
    #[inline]
    pub fn get_mut(&mut self, key: SlotKey) -> Option<&mut T> {
        let slot = self.slots.get_mut(key.index())?;
        match &mut slot.occupancy {
            Occupancy::Occupied(value) if slot.generation == key.generation() => Some(value),
            _ => None,
        }
    }

    /// Removes and returns a live value. A stale key leaves the slab unchanged.
    #[inline]
    pub fn remove(&mut self, key: SlotKey) -> Option<T> {
        let slot = self.slots.get_mut(key.index())?;
        if slot.generation != key.generation() || !matches!(slot.occupancy, Occupancy::Occupied(_))
        {
            return None;
        }
        let reusable = slot.generation != u32::MAX;
        let next = if reusable { self.free } else { None };
        let Occupancy::Occupied(value) =
            core::mem::replace(&mut slot.occupancy, Occupancy::Vacant(next))
        else {
            unreachable!("the slot was checked while exclusively borrowed");
        };
        if reusable {
            self.free = Some(key.0.get() as u32);
        }
        self.len -= 1;
        Some(value)
    }

    /// Borrows occupied values in physical slot order without allocating.
    pub fn values(&self) -> impl Iterator<Item = &T> {
        self.slots.iter().filter_map(|slot| match &slot.occupancy {
            Occupancy::Occupied(value) => Some(value),
            Occupancy::Vacant(_) => None,
        })
    }

    /// Consumes the slab and yields occupied values in physical slot order.
    pub fn into_values(self) -> impl Iterator<Item = T> {
        self.slots
            .into_iter()
            .filter_map(|slot| match slot.occupancy {
                Occupancy::Occupied(value) => Some(value),
                Occupancy::Vacant(_) => None,
            })
    }
}

impl<T> Default for GenerationalSlab<T> {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use std::cell::Cell;

    #[test]
    fn growth_reuse_and_stale_mutations_are_distinct() {
        let mut slab = GenerationalSlab::new();
        assert_eq!(core::mem::size_of::<Option<SlotKey>>(), 8);
        let gone = slab.try_insert(1).unwrap();
        let held = slab.try_insert(2).unwrap();
        for n in 3..128 {
            slab.try_insert(n).unwrap();
        }
        assert_eq!(slab.get(held), Some(&2));
        assert_eq!(slab.remove(gone), Some(1));
        assert!(!slab.contains(gone));
        let current = slab.try_insert(1000).unwrap();
        assert_eq!(current.index(), gone.index());
        assert_ne!(current, gone);
        assert!(slab.get_mut(gone).is_none());
        assert_eq!(slab.remove(gone), None);
        *slab.get_mut(current).unwrap() += 1;
        assert_eq!(slab.len(), 127);
        assert_eq!(slab.values().next(), Some(&1001));
        assert_eq!(slab.into_values().take(3).collect::<Vec<_>>(), [1001, 2, 3]);
    }

    #[test]
    fn final_generation_cannot_alias_any_old_key() {
        let mut slab = GenerationalSlab::new();
        let first = slab.try_insert(1).unwrap();
        slab.remove(first).unwrap();
        slab.slots[first.index()].generation = u32::MAX - 1;

        let final_key = slab.try_insert(2).unwrap();
        assert_eq!(first.index(), final_key.index());
        assert_eq!(final_key.generation(), u32::MAX);
        assert_eq!(slab.remove(final_key), Some(2));
        assert!(slab.is_empty());
        let next = slab.try_insert(3).unwrap();
        assert_ne!(next.index(), final_key.index());
        for stale in [first, final_key] {
            assert_eq!(slab.get(stale), None);
            assert_eq!(slab.remove(stale), None);
        }
    }

    #[test]
    fn temporarily_taking_a_value_does_not_remove_its_slot() {
        let mut slab = GenerationalSlab::new();
        let parked = slab.try_insert(Some(7)).unwrap();
        let value = slab.get_mut(parked).unwrap().take();
        assert_eq!(slab.get(parked), Some(&None));
        assert!(slab.contains(parked));
        let other = slab.try_insert(Some(8)).unwrap();
        assert_ne!(other.index(), parked.index());

        *slab.get_mut(parked).unwrap() = value;
        assert_eq!(slab.remove(parked), Some(Some(7)));
        assert_eq!(slab.remove(other), Some(Some(8)));
        assert!(slab.is_empty());
    }

    #[test]
    fn extracting_values_transfers_ownership_once() {
        #[derive(Debug)]
        struct Owner<'a>(&'a Cell<u32>);

        impl Drop for Owner<'_> {
            fn drop(&mut self) {
                self.0.set(self.0.get() + 1);
            }
        }

        let drops = Cell::new(0);
        let mut slab = GenerationalSlab::new();
        let key = slab.try_insert(Owner(&drops)).unwrap();
        slab.try_insert(Owner(&drops)).unwrap();
        slab.try_insert(Owner(&drops)).unwrap();
        let removed = slab.remove(key).unwrap();
        assert_eq!(drops.get(), 0);
        let mut remaining = slab.into_values();
        let first = remaining.next().unwrap();
        assert_eq!(drops.get(), 0);
        drop(remaining);
        assert_eq!(drops.get(), 1);
        drop((first, removed));
        assert_eq!(drops.get(), 3);
    }
}
