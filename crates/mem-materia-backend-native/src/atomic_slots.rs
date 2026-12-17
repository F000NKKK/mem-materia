//! Atomic slots for packed nonzero 32-bit values.

/// Atomic key for a packed 32-bit payload slot. Scoped to its pool.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct AtomicSlotKey {
    index: usize,
    generation: u32,
}

/// Fixed-capacity atomic storage for nonzero 32-bit payloads.
/// Each slot packs its generation and payload into one atomic word.
/// Exhausted generations retire their slot rather than wrapping.
pub struct AtomicGenerationalPool {
    slots: alloc::vec::Vec<core::sync::atomic::AtomicU64>,
    occupied: alloc::vec::Vec<core::sync::atomic::AtomicU64>,
    full_words: alloc::vec::Vec<core::sync::atomic::AtomicU64>,
}

impl AtomicGenerationalPool {
    /// Preallocates all slots.
    pub fn try_new(capacity: usize) -> Result<Self, mem_materia_core::PoolError> {
        let mut slots = alloc::vec::Vec::new();
        slots
            .try_reserve_exact(capacity)
            .map_err(|_| mem_materia_core::PoolError::Allocation)?;
        slots.resize_with(capacity, || core::sync::atomic::AtomicU64::new(0));
        let mut occupied = alloc::vec::Vec::new();
        let words = capacity.div_ceil(64);
        occupied
            .try_reserve_exact(words)
            .map_err(|_| mem_materia_core::PoolError::Allocation)?;
        occupied.resize_with(words, || core::sync::atomic::AtomicU64::new(0));
        let mut full_words = alloc::vec::Vec::new();
        let summaries = words.div_ceil(64);
        full_words
            .try_reserve_exact(summaries)
            .map_err(|_| mem_materia_core::PoolError::Allocation)?;
        full_words.resize_with(summaries, || core::sync::atomic::AtomicU64::new(0));
        if !capacity.is_multiple_of(64) {
            occupied[words - 1].store(
                u64::MAX << (capacity % 64),
                core::sync::atomic::Ordering::Relaxed,
            );
        }
        Ok(Self {
            slots,
            occupied,
            full_words,
        })
    }

    /// Returns the number of allocated slots, including retired slots.
    pub fn capacity(&self) -> usize {
        self.slots.len()
    }

    /// Searches once from a caller-selected index, without allocating or waiting.
    /// Returns the payload on exhaustion or contention.
    pub fn try_insert_from(
        &self,
        hint: usize,
        value: core::num::NonZeroU32,
    ) -> Result<AtomicSlotKey, core::num::NonZeroU32> {
        let count = self.slots.len();
        if count == 0 {
            return Err(value);
        }
        let start = if hint < count { hint } else { hint % count };
        // Summary bits are advisory. A bit can change between the two
        // passes, so the fallback must not use a complement of a fresh
        // summary read: that could exclude the same word from both passes.
        self.scan_from::<true>(start, value)
            .or_else(|| self.scan_from::<false>(start, value))
            .ok_or(value)
    }

    #[inline]
    fn scan_from<const USE_SUMMARY: bool>(
        &self,
        start: usize,
        value: core::num::NonZeroU32,
    ) -> Option<AtomicSlotKey> {
        use core::sync::atomic::Ordering;
        let count = self.slots.len();
        for (lo, hi) in [(start, count), (0, start)] {
            if lo == hi {
                continue;
            }
            let first_word = lo / 64;
            let last_word = (hi - 1) / 64;
            for summary in first_word / 64..=last_word / 64 {
                let base_word = summary * 64;
                let lower_word = first_word.saturating_sub(base_word);
                let upper_word = (last_word - base_word).min(63);
                let word_hint = if USE_SUMMARY {
                    !self.full_words[summary].load(Ordering::Acquire)
                } else {
                    u64::MAX
                };
                let mut words =
                    word_hint & (u64::MAX << lower_word) & (u64::MAX >> (63 - upper_word));
                while words != 0 {
                    let word = base_word + words.trailing_zeros() as usize;
                    words &= words - 1;
                    let base = word * 64;
                    let lower = lo.saturating_sub(base);
                    let upper = (hi - base).min(64);
                    let mask = (u64::MAX << lower) & (u64::MAX >> (64 - upper));
                    let mut candidates = !self.occupied[word].load(Ordering::Relaxed) & mask;
                    while candidates != 0 {
                        let bit = candidates.trailing_zeros() as usize;
                        candidates &= candidates - 1;
                        if let Some(key) = self.claim_candidate(base + bit, word, 1 << bit, value) {
                            return Some(key);
                        }
                    }
                }
            }
        }
        None
    }

    /// Attempts to claim a specific slot without waiting.
    pub fn try_claim(&self, index: usize, value: core::num::NonZeroU32) -> Option<AtomicSlotKey> {
        use core::sync::atomic::Ordering;
        if index >= self.slots.len() {
            return None;
        }
        let word = index / 64;
        let mask = 1u64 << (index % 64);
        if self.occupied[word].load(Ordering::Relaxed) & mask != 0 {
            return None;
        }
        self.claim_candidate(index, word, mask, value)
    }

    #[inline]
    fn claim_candidate(
        &self,
        index: usize,
        word: usize,
        mask: u64,
        value: core::num::NonZeroU32,
    ) -> Option<AtomicSlotKey> {
        use core::sync::atomic::Ordering;
        let bitmap = &self.occupied[word];
        let slot = &self.slots[index];
        // The atomic claim is still authoritative, even if a competing
        // worker claimed the slot after the search read the bitmap.
        let previous = bitmap.fetch_or(mask, Ordering::AcqRel);
        if previous & mask != 0 {
            return None;
        }
        if previous | mask == u64::MAX {
            let summary = &self.full_words[word / 64];
            let flag = 1u64 << (word % 64);
            summary.fetch_or(flag, Ordering::AcqRel);
            // A concurrent release may have happened before publication.
            if bitmap.load(Ordering::Acquire) != u64::MAX {
                summary.fetch_and(!flag, Ordering::Release);
            }
        }
        let old = slot.load(Ordering::Relaxed);
        let Some(generation) = ((old >> 32) as u32).checked_add(1) else {
            // Permanently retired; keep the bitmap bit set.
            return None;
        };
        debug_assert_eq!(old as u32, 0);
        let new = (u64::from(generation) << 32) | u64::from(value.get());
        slot.store(new, Ordering::Release);
        Some(AtomicSlotKey { index, generation })
    }

    /// Reads the payload only if the generation is current.
    pub fn get(&self, key: AtomicSlotKey) -> Option<core::num::NonZeroU32> {
        let word = self
            .slots
            .get(key.index)?
            .load(core::sync::atomic::Ordering::Acquire);
        if (word >> 32) as u32 != key.generation {
            return None;
        }
        core::num::NonZeroU32::new(word as u32)
    }

    /// Removes the current payload with a single compare-and-exchange attempt.
    pub fn remove(&self, key: AtomicSlotKey) -> Option<core::num::NonZeroU32> {
        use core::sync::atomic::Ordering;
        let slot = self.slots.get(key.index)?;
        let old = slot.load(Ordering::Acquire);
        if (old >> 32) as u32 != key.generation {
            return None;
        }
        let value = core::num::NonZeroU32::new(old as u32)?;
        slot.compare_exchange(
            old,
            old & 0xffff_ffff_0000_0000,
            Ordering::AcqRel,
            Ordering::Relaxed,
        )
        .ok()?;
        if key.generation != u32::MAX {
            let word = key.index / 64;
            let previous =
                self.occupied[word].fetch_and(!(1u64 << (key.index % 64)), Ordering::AcqRel);
            // Only a full-to-nonfull transition needs to invalidate the summary.
            if previous == u64::MAX {
                self.full_words[word / 64].fetch_and(!(1u64 << (word % 64)), Ordering::Release);
            }
        }
        Some(value)
    }
}

#[cfg(test)]
mod atomic_slot_tests {
    extern crate std;
    use super::*;
    use core::num::NonZeroU32;

    #[test]
    fn concurrent_claim_and_remove_preserve_exclusivity() {
        let pool = AtomicGenerationalPool::try_new(1).unwrap();
        let value = NonZeroU32::new(7).unwrap();
        std::thread::scope(|scope| {
            for _ in 0..8 {
                let pool = &pool;
                scope.spawn(move || {
                    for _ in 0..10_000 {
                        let key = loop {
                            if let Some(key) = pool.try_claim(0, value) {
                                break key;
                            }
                            std::thread::yield_now();
                        };
                        assert_eq!(pool.get(key), Some(value));
                        assert_eq!(pool.remove(key), Some(value));
                        assert_eq!(pool.remove(key), None);
                    }
                });
            }
        });
        let word = pool.slots[0].load(core::sync::atomic::Ordering::Relaxed);
        assert_eq!(word >> 32, 80_000);
        assert_eq!(word as u32, 0);
    }

    #[test]
    fn concurrent_search_reuses_every_vacancy_across_summary_words() {
        use alloc::vec::Vec;
        use std::{sync::Barrier, thread};

        const CAPACITY: usize = 4098;
        const VACANT: [usize; 8] = [0, 63, 64, 127, 128, 4095, 4096, 4097];
        const ITERATIONS: u32 = 2000;
        let pool = AtomicGenerationalPool::try_new(CAPACITY).unwrap();
        let held: Vec<_> = (0..CAPACITY)
            .filter(|index| !VACANT.contains(index))
            .map(|index| pool.try_claim(index, NonZeroU32::MAX).unwrap())
            .collect();
        let start = Barrier::new(VACANT.len());
        thread::scope(|scope| {
            for worker in 0..VACANT.len() {
                let (pool, start) = (&pool, &start);
                scope.spawn(move || {
                    start.wait();
                    for pass in 0..ITERATIONS {
                        let value =
                            NonZeroU32::new(((worker as u32 + 1) << 16) | (pass + 1)).unwrap();
                        let hint = VACANT[(worker + pass as usize) % VACANT.len()];
                        let key = (0..4096)
                            .find_map(|_| match pool.try_insert_from(hint, value) {
                                Ok(key) => Some(key),
                                Err(returned) => {
                                    assert_eq!(returned, value);
                                    thread::yield_now();
                                    None
                                }
                            })
                            .expect("bounded retry found a vacant slot");
                        assert!(VACANT.contains(&key.index));
                        assert_eq!(pool.get(key), Some(value));
                        assert_eq!(pool.remove(key), Some(value));
                        assert_eq!(pool.get(key), None);
                        assert_eq!(pool.remove(key), None);
                    }
                });
            }
        });

        let recovered: Vec<_> = VACANT
            .into_iter()
            .map(|index| {
                let key = pool.try_insert_from(index, NonZeroU32::MIN).unwrap();
                assert_eq!(key.index, index);
                key
            })
            .collect();
        assert_eq!(
            pool.try_insert_from(0, NonZeroU32::MIN),
            Err(NonZeroU32::MIN)
        );
        for key in recovered {
            assert_eq!(pool.remove(key), Some(NonZeroU32::MIN));
        }
        for key in held {
            assert_eq!(pool.remove(key), Some(NonZeroU32::MAX));
        }
    }

    #[test]
    fn last_generation_is_retired_after_removal() {
        use core::sync::atomic::Ordering;
        let pool = AtomicGenerationalPool::try_new(1).unwrap();
        pool.slots[0].store(u64::from(u32::MAX - 1) << 32, Ordering::Relaxed);
        let value = NonZeroU32::new(1).unwrap();
        let key = pool.try_claim(0, value).unwrap();
        assert_eq!(key.generation, u32::MAX);
        assert_eq!(pool.remove(key), Some(value));
        assert_eq!(pool.get(key), None);
        assert_eq!(pool.try_claim(0, value), None);
        assert_eq!(pool.try_insert_from(0, value), Err(value));
        assert_eq!(pool.occupied[0].load(Ordering::Relaxed), u64::MAX);
    }

    #[test]
    fn summary_tracks_full_to_nonfull_transition() {
        use core::sync::atomic::Ordering;
        let pool = AtomicGenerationalPool::try_new(65).unwrap();
        let value = NonZeroU32::new(1).unwrap();
        let first = pool.try_claim(0, value).unwrap();
        for index in 1..64 {
            pool.try_claim(index, value).unwrap();
        }
        let tail = pool.try_claim(64, value).unwrap();
        assert_eq!(pool.full_words[0].load(Ordering::Relaxed), 3);
        assert_eq!(pool.remove(first), Some(value));
        assert_eq!(pool.full_words[0].load(Ordering::Relaxed), 2);
        assert_eq!(pool.remove(tail), Some(value));
        assert_eq!(pool.full_words[0].load(Ordering::Relaxed), 0);
    }

    #[test]
    fn stale_summary_cannot_hide_free_slots() {
        let pool = AtomicGenerationalPool::try_new(4097).unwrap();
        for word in &pool.full_words {
            word.store(u64::MAX, core::sync::atomic::Ordering::Relaxed);
        }
        let value = NonZeroU32::new(1).unwrap();
        let key = pool.try_insert_from(4096, value).unwrap();
        assert_eq!(key.index, 4096);
        assert_eq!(pool.remove(key), Some(value));
    }

    #[test]
    fn fallback_finds_word_when_its_summary_bit_changes_between_passes() {
        use core::sync::atomic::Ordering;
        let pool = AtomicGenerationalPool::try_new(65).unwrap();
        let value = NonZeroU32::MIN;
        let live: alloc::vec::Vec<_> = (0..64)
            .map(|index| pool.try_claim(index, value).unwrap())
            .collect();

        pool.full_words[0].store(3, Ordering::Relaxed);
        assert!(pool.scan_from::<true>(64, value).is_none());
        // Emulate a delayed update clearing the hint after the first pass.
        pool.full_words[0].store(1, Ordering::Relaxed);
        let key = pool.scan_from::<false>(64, value).unwrap();
        assert_eq!(key.index, 64);
        assert_eq!(pool.remove(key), Some(value));
        for key in live {
            assert_eq!(pool.remove(key), Some(value));
        }
    }

    #[test]
    fn bitmap_search_crosses_word_boundaries() {
        let pool = AtomicGenerationalPool::try_new(130).unwrap();
        let value = NonZeroU32::new(1).unwrap();
        let mut keys = alloc::vec::Vec::new();
        for index in 0..130 {
            let key = pool.try_insert_from(0, value).unwrap();
            assert_eq!(key.index, index);
            keys.push(key);
        }
        assert_eq!(pool.try_insert_from(129, value), Err(value));
        for index in [0, 63, 64, 127, 128, 129] {
            assert_eq!(pool.remove(keys[index]), Some(value));
        }
        for index in [128, 129, 0, 63, 64, 127] {
            assert_eq!(pool.try_insert_from(128, value).unwrap().index, index);
        }
        assert_eq!(pool.try_insert_from(0, value), Err(value));
    }

    #[test]
    fn insertion_wraps_and_skips_retired_slots() {
        use core::sync::atomic::Ordering;
        let pool = AtomicGenerationalPool::try_new(3).unwrap();
        let value = NonZeroU32::new(7).unwrap();
        pool.slots[2].store(u64::from(u32::MAX) << 32, Ordering::Relaxed);
        let first = pool.try_insert_from(2, value).unwrap();
        assert_eq!(first.index, 0);
        let second = pool.try_insert_from(2, value).unwrap();
        assert_eq!(second.index, 1);
        assert_eq!(pool.try_insert_from(2, value), Err(value));
        assert_eq!(pool.remove(first), Some(value));
        assert_eq!(pool.try_insert_from(2, value).unwrap().index, 0);
        assert_eq!(
            AtomicGenerationalPool::try_new(0)
                .unwrap()
                .try_insert_from(0, value),
            Err(value)
        );
    }

    #[test]
    fn repeated_payload_does_not_revive_stale_key() {
        let pool = AtomicGenerationalPool::try_new(1).unwrap();
        let value = NonZeroU32::new(7).unwrap();
        let old = pool.try_claim(0, value).unwrap();
        assert_eq!(pool.remove(old), Some(value));
        let new = pool.try_claim(0, value).unwrap();
        assert_ne!(old, new);
        assert_eq!(pool.get(old), None);
        assert_eq!(pool.remove(old), None);
        assert_eq!(pool.get(new), Some(value));
    }
}
