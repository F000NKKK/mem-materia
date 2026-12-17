use alloc::vec::Vec;

enum Slot<T> {
    Occupied(T),
    Free(Option<usize>),
}

/// Indexed storage with reusable vacant slots.
///
/// Removed indices may be reused; callers must not retain stale indices.
pub struct Slab<T> {
    slots: Vec<Slot<T>>,
    free: Option<usize>,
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
            free: None,
            len: 0,
        }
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
        let index = if let Some(index) = self.free {
            let Slot::Free(next) = &self.slots[index] else {
                unreachable!("free list invariant");
            };
            self.free = *next;
            self.slots[index] = Slot::Occupied(value);
            index
        } else {
            let index = self.slots.len();
            self.slots.push(Slot::Occupied(value));
            index
        };
        self.len += 1;
        index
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
        let slot = self.slots.get_mut(index)?;
        if matches!(slot, Slot::Free(_)) {
            return None;
        }
        let Slot::Occupied(value) = core::mem::replace(slot, Slot::Free(self.free)) else {
            unreachable!("occupied slot invariant");
        };
        self.free = Some(index);
        self.len -= 1;
        Some(value)
    }
}
