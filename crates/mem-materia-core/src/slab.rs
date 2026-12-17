use alloc::vec::Vec;

enum Slot<T> {
    Occupied(T),
    Free(usize),
}

/// Indexed storage with reusable vacant slots.
///
/// Removed indices may be reused; callers must not retain stale indices.
pub struct Slab<T> {
    slots: Vec<Slot<T>>,
    free: usize,
    len: usize,
}

impl<T> Default for Slab<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> Slab<T> {
    /// Creates empty storage without allocating.
    pub const fn new() -> Self {
        Self {
            slots: Vec::new(),
            free: usize::MAX,
            len: 0,
        }
    }

    /// Reserves space for at least `additional` more simultaneous values.
    pub fn try_reserve(&mut self, additional: usize) -> Result<(), crate::PoolError> {
        let vacant = self.slots.len() - self.len;
        self.slots
            .try_reserve(additional.saturating_sub(vacant))
            .map_err(|_| crate::PoolError::Allocation)
    }

    /// Returns the number of values that fit without further allocation.
    pub fn capacity(&self) -> usize {
        self.slots.capacity()
    }

    /// Returns the number of occupied slots.
    pub fn len(&self) -> usize {
        self.len
    }

    /// Returns whether no slots are occupied.
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Inserts a value, reusing a vacant slot when available.
    pub fn insert(&mut self, value: T) -> usize {
        self.insert_entry(value).0
    }

    /// Removes all values while retaining allocated storage.
    ///
    /// If a value's destructor panics, the remaining entries stay valid.
    pub fn clear(&mut self) {
        if self.len == 0 {
            return;
        }
        for index in 0..self.slots.len() {
            drop(self.remove(index));
            if self.len == 0 {
                break;
            }
        }
    }

    /// Iterates over occupied slots in index order.
    pub fn iter(&self) -> impl Iterator<Item = (usize, &T)> {
        self.slots
            .iter()
            .enumerate()
            .filter_map(|(index, slot)| match slot {
                Slot::Occupied(value) => Some((index, value)),
                Slot::Free(_) => None,
            })
            .take(self.len)
    }

    /// Inserts only if existing storage can hold the value, without allocating.
    pub fn try_insert_reserved(&mut self, value: T) -> Result<usize, T> {
        if self.len == self.slots.capacity() {
            return Err(value);
        }
        Ok(self.insert(value))
    }

    /// Inserts without panicking on allocation failure, returning the input on failure.
    pub fn try_insert(&mut self, value: T) -> Result<usize, T> {
        self.try_insert_entry(value).map(|(index, _)| index)
    }

    #[inline]
    fn try_insert_entry(&mut self, value: T) -> Result<(usize, &mut T), T> {
        if self.free == usize::MAX
            && self.slots.len() == self.slots.capacity()
            && self.slots.try_reserve(1).is_err()
        {
            return Err(value);
        }
        Ok(self.insert_entry(value))
    }

    #[inline]
    fn insert_entry(&mut self, value: T) -> (usize, &mut T) {
        let (index, slot) = if self.free != usize::MAX {
            let index = self.free;
            let slot = &mut self.slots[index];
            let Slot::Free(next) = *slot else {
                unreachable!("free list invariant");
            };
            self.free = next;
            *slot = Slot::Occupied(value);
            (index, slot)
        } else {
            let index = self.slots.len();
            self.slots.push(Slot::Occupied(value));
            (index, self.slots.last_mut().expect("just pushed"))
        };
        self.len += 1;
        let Slot::Occupied(value) = slot else {
            unreachable!("newly occupied slot");
        };
        (index, value)
    }

    /// Returns whether an index currently holds a value.
    pub fn contains(&self, index: usize) -> bool {
        self.get(index).is_some()
    }

    /// Borrows an occupied slot.
    pub fn get(&self, index: usize) -> Option<&T> {
        match self.slots.get(index)? {
            Slot::Occupied(value) => Some(value),
            Slot::Free(_) => None,
        }
    }

    /// Mutably borrows an occupied slot.
    pub fn get_mut(&mut self, index: usize) -> Option<&mut T> {
        match self.slots.get_mut(index)? {
            Slot::Occupied(value) => Some(value),
            Slot::Free(_) => None,
        }
    }

    /// Removes a value and makes its index available for reuse.
    pub fn remove(&mut self, index: usize) -> Option<T> {
        self.remove_if(index, |_| true)
    }

    #[inline]
    fn remove_if(&mut self, index: usize, predicate: impl FnOnce(&T) -> bool) -> Option<T> {
        let slot = self.slots.get_mut(index)?;
        match slot {
            Slot::Occupied(value) if predicate(value) => {}
            _ => return None,
        }
        let Slot::Occupied(value) = core::mem::replace(slot, Slot::Free(self.free)) else {
            unreachable!("occupied slot invariant");
        };
        self.free = index;
        self.len -= 1;
        Some(value)
    }
}

/// A key valid only for the lifetime of a particular insertion.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct GenerationKey {
    index: usize,
    generation: u64,
}

impl GenerationKey {
    /// A marker that never identifies a live insertion.
    pub const INVALID: Self = Self {
        index: usize::MAX,
        generation: u64::MAX,
    };

    /// Returns the slot index.
    pub const fn index(self) -> usize {
        self.index
    }

    /// Returns the insertion generation.
    pub const fn generation(self) -> u64 {
        self.generation
    }
}

/// Indexed storage that rejects stale keys from the same slab.
///
/// Generations never wrap. Keys are not interchangeable between slabs.
pub struct GenerationalSlab<T> {
    slots: Slab<(u64, T)>,
    next_generation: u64,
}

impl<T> Default for GenerationalSlab<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> GenerationalSlab<T> {
    /// Creates empty storage without allocating.
    pub const fn new() -> Self {
        Self {
            slots: Slab::new(),
            next_generation: 0,
        }
    }

    /// Reserves space for at least `additional` more simultaneous values.
    pub fn try_reserve(&mut self, additional: usize) -> Result<(), crate::PoolError> {
        self.slots.try_reserve(additional)
    }

    /// Returns the number of values that fit without further allocation.
    pub fn capacity(&self) -> usize {
        self.slots.capacity()
    }

    /// Returns the number of occupied slots.
    pub fn len(&self) -> usize {
        self.slots.len()
    }

    /// Returns whether no slots are occupied.
    pub fn is_empty(&self) -> bool {
        self.slots.is_empty()
    }

    /// Inserts a value, returning it unchanged on allocation or generation exhaustion.
    pub fn try_insert(&mut self, value: T) -> Result<GenerationKey, T> {
        let generation = self.next_generation;
        let Some(next) = generation.checked_add(1) else {
            return Err(value);
        };
        let index = self
            .slots
            .try_insert((generation, value))
            .map_err(|(_, value)| value)?;
        self.next_generation = next;
        Ok(GenerationKey { index, generation })
    }

    /// Inserts a value and borrows the new slot without another lookup.
    #[inline]
    pub fn try_insert_entry(&mut self, value: T) -> Result<(GenerationKey, &mut T), T> {
        let generation = self.next_generation;
        let Some(next) = generation.checked_add(1) else {
            return Err(value);
        };
        let (index, (_, entry)) = self
            .slots
            .try_insert_entry((generation, value))
            .map_err(|(_, value)| value)?;
        self.next_generation = next;
        Ok((GenerationKey { index, generation }, entry))
    }

    /// Consumes the slab, yielding live values in index order without allocating.
    pub fn into_values(self) -> impl Iterator<Item = T> {
        self.slots
            .slots
            .into_iter()
            .filter_map(|slot| match slot {
                Slot::Occupied((_, value)) => Some(value),
                Slot::Free(_) => None,
            })
            .take(self.slots.len)
    }

    /// Inserts without allocating or wrapping the generation counter.
    pub fn try_insert_reserved(&mut self, value: T) -> Result<GenerationKey, T> {
        let generation = self.next_generation;
        let Some(next) = generation.checked_add(1) else {
            return Err(value);
        };
        let index = self
            .slots
            .try_insert_reserved((generation, value))
            .map_err(|(_, value)| value)?;
        self.next_generation = next;
        Ok(GenerationKey { index, generation })
    }

    /// Removes all values without resetting the generation counter.
    pub fn clear(&mut self) {
        self.slots.clear();
    }

    /// Iterates over live keys and values in index order.
    pub fn iter(&self) -> impl Iterator<Item = (GenerationKey, &T)> {
        self.slots.iter().map(|(index, (generation, value))| {
            (
                GenerationKey {
                    index,
                    generation: *generation,
                },
                value,
            )
        })
    }

    /// Returns whether the key identifies a live insertion.
    pub fn contains(&self, key: GenerationKey) -> bool {
        self.get(key).is_some()
    }

    /// Borrows a value if the key still identifies its insertion.
    pub fn get(&self, key: GenerationKey) -> Option<&T> {
        let (generation, value) = self.slots.get(key.index)?;
        (*generation == key.generation).then_some(value)
    }

    /// Mutably borrows a value if its key is current.
    pub fn get_mut(&mut self, key: GenerationKey) -> Option<&mut T> {
        let (generation, value) = self.slots.get_mut(key.index)?;
        (*generation == key.generation).then_some(value)
    }

    /// Removes a value if its key is current.
    pub fn remove(&mut self, key: GenerationKey) -> Option<T> {
        self.slots
            .remove_if(key.index, |(generation, _)| *generation == key.generation)
            .map(|(_, value)| value)
    }
}

/// Bounded generational storage with preallocated slot capacity.
pub struct GenerationalPool<T> {
    slab: GenerationalSlab<T>,
    capacity: usize,
}

impl<T> GenerationalPool<T> {
    /// Allocates storage for at most `capacity` simultaneous values.
    pub fn try_new(capacity: usize) -> Result<Self, crate::PoolError> {
        let mut slab = GenerationalSlab::new();
        slab.slots
            .slots
            .try_reserve_exact(capacity)
            .map_err(|_| crate::PoolError::Allocation)?;
        Ok(Self { slab, capacity })
    }

    /// Returns the maximum number of simultaneous values.
    pub fn capacity(&self) -> usize {
        self.capacity
    }

    /// Returns the number of live values.
    pub fn len(&self) -> usize {
        self.slab.len()
    }

    /// Returns whether no values are live.
    pub fn is_empty(&self) -> bool {
        self.slab.is_empty()
    }

    /// Inserts without allocating, or returns the input if no key is available.
    pub fn try_insert(&mut self, value: T) -> Result<GenerationKey, T> {
        if self.len() == self.capacity {
            return Err(value);
        }
        self.slab.try_insert_reserved(value)
    }

    /// Consumes the pool and yields live values in slot order without allocating.
    pub fn into_values(self) -> impl Iterator<Item = T> {
        self.slab.into_values()
    }

    /// Removes all values while retaining the pool's reserved capacity.
    pub fn clear(&mut self) {
        self.slab.clear();
    }

    /// Iterates over live keys and values in index order.
    pub fn iter(&self) -> impl Iterator<Item = (GenerationKey, &T)> {
        self.slab.iter()
    }

    /// Returns whether the key identifies a live insertion.
    pub fn contains(&self, key: GenerationKey) -> bool {
        self.slab.contains(key)
    }

    /// Borrows a live value.
    pub fn get(&self, key: GenerationKey) -> Option<&T> {
        self.slab.get(key)
    }

    /// Mutably borrows a live value.
    pub fn get_mut(&mut self, key: GenerationKey) -> Option<&mut T> {
        self.slab.get_mut(key)
    }

    /// Removes a live value and releases its slot.
    pub fn remove(&mut self, key: GenerationKey) -> Option<T> {
        self.slab.remove(key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    extern crate std;

    #[derive(Debug)]
    struct DropProbe<'a> {
        id: usize,
        drops: &'a [core::cell::Cell<u8>],
        panic: bool,
    }

    impl Drop for DropProbe<'_> {
        fn drop(&mut self) {
            let count = &self.drops[self.id];
            count.set(count.get() + 1);
            assert!(!self.panic, "intentional destructor panic");
        }
    }

    #[test]
    fn interrupted_clear_leaves_live_keys_and_reserved_storage_valid() {
        let drops = core::array::from_fn::<_, 4, _>(|_| core::cell::Cell::new(0));
        let probe = |id, panic| DropProbe {
            id,
            drops: &drops,
            panic,
        };
        let mut pool = GenerationalPool::try_new(3).unwrap();
        let cleared = pool.try_insert(probe(0, false)).unwrap();
        let panicked = pool.try_insert(probe(1, true)).unwrap();
        let retained = pool.try_insert(probe(2, false)).unwrap();

        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| pool.clear()));
        assert!(result.is_err());
        assert_eq!(pool.capacity(), 3);
        assert_eq!(pool.len(), 1);
        assert!(!pool.contains(cleared));
        assert!(!pool.contains(panicked));
        assert_eq!(pool.get(retained).map(|probe| probe.id), Some(2));

        let replacement = pool.try_insert(probe(3, false)).unwrap();
        assert_eq!(replacement.index(), panicked.index());
        assert_ne!(replacement, panicked);
        assert!(pool.remove(panicked).is_none());
        pool.clear();
        assert!(pool.is_empty());
        assert_eq!(drops.each_ref().map(|count| count.get()), [1, 1, 1, 1]);
    }

    #[test]
    fn partially_consumed_slab_drops_each_remaining_value_once() {
        let drops = core::array::from_fn::<_, 4, _>(|_| core::cell::Cell::new(0));
        let probe = |id| DropProbe {
            id,
            drops: &drops,
            panic: false,
        };
        let mut slab = GenerationalSlab::new();
        let ids = [0, 1, 2, 3].map(|id| slab.try_insert(probe(id)).unwrap());
        drop(slab.remove(ids[1]).unwrap());

        let mut values = slab.into_values();
        let extracted = values.next().unwrap();
        assert_eq!(extracted.id, 0);
        drop(values);
        assert_eq!(drops.each_ref().map(|count| count.get()), [0, 1, 1, 1]);
        drop(extracted);
        assert_eq!(drops.each_ref().map(|count| count.get()), [1, 1, 1, 1]);
    }

    #[test]
    fn bounded_pool_churn_preserves_capacity_and_rejects_stale_keys() {
        let mut pool = GenerationalPool::try_new(257).unwrap();
        let mut keys = Vec::new();
        for index in 0..257 {
            keys.push(pool.try_insert(index).unwrap());
        }
        for step in 0..100_000 {
            let index = (step * 73) % keys.len();
            let stale = keys[index];
            assert!(pool.remove(stale).is_some());
            let fresh = pool.try_insert(step).unwrap();
            assert_eq!(fresh.index(), stale.index());
            assert_ne!(fresh, stale);
            assert!(pool.get(stale).is_none());
            assert!(pool.remove(stale).is_none());
            assert_eq!(pool.get(fresh), Some(&step));
            keys[index] = fresh;
        }
        assert_eq!(pool.len(), 257);
        assert_eq!(pool.capacity(), 257);
        assert_eq!(pool.iter().count(), 257);
    }

    #[test]
    fn reserved_insert_never_grows_or_consumes_generation_on_failure() {
        let mut slab = GenerationalSlab::new();
        assert_eq!(slab.try_insert_reserved(10), Err(10));
        slab.try_reserve(1).unwrap();
        let capacity = slab.capacity();
        for generation in 0..capacity {
            let key = slab.try_insert_reserved(generation).unwrap();
            assert_eq!(key.generation(), generation as u64);
        }
        assert_eq!(slab.try_insert_reserved(99), Err(99));
        assert_eq!(slab.capacity(), capacity);
        assert_eq!(slab.next_generation, capacity as u64);
    }

    #[test]
    fn sparse_iteration_stops_after_all_live_entries() {
        let mut slab = Slab::new();
        for value in 0..1024 {
            slab.insert(value);
        }
        for index in 1..1024 {
            slab.remove(index);
        }
        assert!(slab.iter().eq([(0, &0)]));
        slab.remove(0);
        assert_eq!(slab.iter().next(), None);
    }

    #[test]
    fn compact_free_list_reuses_multiple_slots_in_lifo_order() {
        let mut slab = Slab::new();
        for value in 0..4 {
            slab.insert(value);
        }
        assert_eq!(slab.remove(1), Some(1));
        assert_eq!(slab.remove(3), Some(3));
        assert_eq!(slab.try_insert(10), Ok(3));
        assert_eq!(slab.try_insert(20), Ok(1));
        assert_eq!(slab.try_insert(30), Ok(4));
        assert_eq!(slab.len(), 5);
    }

    #[test]
    fn membership_tracks_live_generations() {
        let mut pool = GenerationalPool::try_new(1).unwrap();
        let old = pool.try_insert(10).unwrap();
        assert!(pool.contains(old));
        pool.remove(old);
        assert!(!pool.contains(old));
        let current = pool.try_insert(20).unwrap();
        assert!(!pool.contains(old));
        assert!(pool.contains(current));
    }

    #[test]
    fn clear_preserves_capacity_and_invalidates_old_keys() {
        let mut pool = GenerationalPool::try_new(2).unwrap();
        let a = pool.try_insert(10).unwrap();
        let b = pool.try_insert(20).unwrap();
        pool.clear();
        assert!(pool.is_empty());
        assert_eq!(pool.capacity(), 2);
        let c = pool.try_insert(30).unwrap();
        let d = pool.try_insert(40).unwrap();
        assert_eq!(pool.get(a), None);
        assert_eq!(pool.get(b), None);
        assert_eq!(pool.get(c), Some(&30));
        assert_eq!(pool.get(d), Some(&40));
        assert_eq!(pool.try_insert(50), Err(50));
    }

    #[test]
    fn fallible_insert_reuses_reserved_storage() {
        let mut slab = Slab::new();
        slab.try_reserve(1).unwrap();
        let capacity = slab.slots.capacity();
        let index = slab.try_insert(10).unwrap();
        assert_eq!(slab.remove(index), Some(10));
        assert_eq!(slab.try_insert(20), Ok(index));
        assert_eq!(slab.slots.capacity(), capacity);
    }

    #[test]
    fn iteration_skips_vacancies_and_returns_current_keys() {
        let mut slab = GenerationalSlab::new();
        let old = slab.try_insert(10).unwrap();
        let live = slab.try_insert(20).unwrap();
        slab.remove(old);
        assert!(slab.iter().eq([(live, &20)]));
        let current = slab.try_insert(30).unwrap();
        assert!(slab.iter().eq([(current, &30), (live, &20)]));
    }

    #[test]
    fn reserve_accounts_for_existing_vacancies() {
        let mut slab = Slab::new();
        for value in 0..8 {
            slab.insert(value);
        }
        for index in 0..4 {
            slab.remove(index);
        }
        slab.try_reserve(12).unwrap();
        let capacity = slab.slots.capacity();
        for value in 0..12 {
            slab.insert(value);
        }
        assert_eq!(slab.len(), 16);
        assert_eq!(slab.slots.capacity(), capacity);
    }

    #[test]
    fn bounded_pool_reuses_slots_without_growing() {
        let mut pool = GenerationalPool::try_new(1).unwrap();
        let old = pool.try_insert(10).unwrap();
        assert_eq!(pool.try_insert(20), Err(20));
        assert_eq!(pool.remove(old), Some(10));
        let current = pool.try_insert(20).unwrap();
        assert_eq!(old.index(), current.index());
        assert_eq!(pool.get(old), None);
        assert_eq!(pool.get(current), Some(&20));
        assert_eq!(pool.capacity(), 1);
        assert_eq!(pool.len(), 1);
    }

    #[test]
    fn zero_capacity_pool_rejects_insertions() {
        let mut pool = GenerationalPool::try_new(0).unwrap();
        assert_eq!(pool.try_insert(10), Err(10));
        assert!(pool.is_empty());
    }

    #[test]
    fn slab_reuses_vacancies_without_disturbing_live_values() {
        let mut slab = Slab::new();
        let a = slab.insert(10);
        let b = slab.insert(20);
        let c = slab.insert(30);
        assert_eq!(slab.remove(b), Some(20));
        assert_eq!(slab.remove(b), None);
        assert_eq!(slab.get(b), None);
        assert_eq!(slab.insert(40), b);
        assert_eq!(slab.get(a), Some(&10));
        assert_eq!(slab.get(c), Some(&30));
        assert_eq!(slab.len(), 3);
        assert_eq!(slab.remove(usize::MAX), None);
        *slab.get_mut(b).unwrap() = 50;
        assert_eq!(slab.remove(b), Some(50));
        assert_eq!(slab.remove(a), Some(10));
        assert_eq!(slab.remove(c), Some(30));
        assert!(slab.is_empty());
    }

    #[test]
    fn stale_keys_cannot_read_mutate_or_remove_reused_slots() {
        let mut slab = GenerationalSlab::new();
        let old = slab.try_insert(10).unwrap();
        assert_eq!(slab.remove(old), Some(10));
        let current = slab.try_insert(20).unwrap();
        assert_eq!(old.index(), current.index());
        assert_ne!(old.generation(), current.generation());
        assert_eq!(slab.get(old), None);
        assert_eq!(slab.get_mut(old), None);
        assert_eq!(slab.remove(old), None);
        *slab.get_mut(current).unwrap() = 30;
        assert_eq!(slab.get(current), Some(&30));
        assert_eq!(slab.len(), 1);
    }

    #[test]
    fn generation_exhaustion_preserves_live_values_and_rejected_input() {
        let mut slab = GenerationalSlab::new();
        slab.next_generation = u64::MAX - 1;
        let key = slab.try_insert(10).unwrap();
        assert_eq!(key.generation(), u64::MAX - 1);
        assert_eq!(slab.try_insert(20), Err(20));
        assert_eq!(slab.get(key), Some(&10));
        assert_eq!(slab.remove(key), Some(10));
        assert_eq!(slab.try_insert(30), Err(30));
        assert!(slab.is_empty());
    }

    #[test]
    fn repeated_reuse_does_not_grow_slot_storage() {
        let mut slab = GenerationalSlab::new();
        for value in 0..10_000 {
            let key = slab.try_insert(value).unwrap();
            assert_eq!(key.index(), 0);
            assert_eq!(slab.remove(key), Some(value));
            assert_eq!(slab.get(key), None);
        }
        assert_eq!(slab.slots.slots.len(), 1);
    }
}

#[cfg(test)]
mod entry_integration_tests {
    use super::*;

    #[test]
    fn reused_entry_returns_mutable_value_and_drain_skips_holes() {
        let mut slab = GenerationalSlab::new();
        let (removed, _) = slab.try_insert_entry(0).unwrap();
        let (retained, _) = slab.try_insert_entry(1).unwrap();
        let (hole, _) = slab.try_insert_entry(2).unwrap();
        assert_eq!(slab.remove(hole), Some(2));
        assert_eq!(slab.remove(removed), Some(0));
        let (reused, value) = slab.try_insert_entry(3).unwrap();
        *value = 4;
        assert_eq!(removed.index(), reused.index());
        assert_ne!(removed, reused);
        assert!(slab.get(removed).is_none());
        assert!(slab.get(GenerationKey::INVALID).is_none());
        assert_eq!(slab.get(retained), Some(&1));
        assert_eq!(slab.into_values().collect::<Vec<_>>(), [4, 1]);
    }

    #[test]
    fn exhausted_entry_returns_value_without_publishing_a_slot() {
        let mut slab = GenerationalSlab::new();
        slab.next_generation = u64::MAX;
        assert_eq!(slab.try_insert_entry(7), Err(7));
        assert!(slab.is_empty());
    }
}
