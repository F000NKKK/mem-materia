//! Aligned byte storage backed by Rust's global allocator.
#![no_std]
#![deny(unsafe_op_in_unsafe_fn)]
#![warn(missing_docs)]

extern crate alloc;
#[cfg(any(feature = "runtime-dispatch", feature = "aligned-pool"))]
extern crate std;

#[cfg(feature = "runtime-dispatch")]
pub mod hardware;

#[cfg(feature = "aligned-pool")]
mod aligned_pool;
#[cfg(feature = "aligned-pool")]
pub use aligned_pool::{AlignedLease, AlignedPool};

mod pool;
pub use pool::{BorrowedBatch, BorrowedGroup, BorrowedPoolLease, PoolError, PoolLease, SlabPool};

use alloc::alloc::{alloc_zeroed, dealloc};
use core::{alloc::Layout, fmt, ptr::NonNull, slice};
use mem_materia_platform::StorageProvider;

/// The global allocator could not satisfy the requested layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AllocationError;

impl fmt::Display for AllocationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("aligned allocation failed")
    }
}

impl core::error::Error for AllocationError {}

/// Provider backed by Rust's global allocator, not an OS page mapping.
#[derive(Debug, Default, Clone, Copy)]
pub struct GlobalHeap;

/// An exclusively owned, zero-initialized, aligned allocation.
pub struct AlignedStorage {
    pointer: NonNull<u8>,
    layout: Layout,
}

impl fmt::Debug for AlignedStorage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AlignedStorage")
            .field("layout", &self.layout)
            .finish_non_exhaustive()
    }
}

// SAFETY: the owner uniquely owns its allocation, and the global allocator
// permits deallocation from another thread. Mutable access requires &mut.
unsafe impl Send for AlignedStorage {}
// SAFETY: shared access exposes only immutable initialized bytes.
unsafe impl Sync for AlignedStorage {}

impl StorageProvider for GlobalHeap {
    type Storage = AlignedStorage;
    type Error = AllocationError;

    fn allocate(&self, layout: Layout) -> Result<Self::Storage, Self::Error> {
        let pointer = if layout.size() == 0 {
            // Non-null and aligned, never dereferenced or deallocated.
            NonNull::new(layout.align() as *mut u8).expect("nonzero alignment")
        } else {
            // SAFETY: Layout is valid and its size is nonzero.
            NonNull::new(unsafe { alloc_zeroed(layout) }).ok_or(AllocationError)?
        };
        Ok(AlignedStorage { pointer, layout })
    }
}

impl AsRef<[u8]> for AlignedStorage {
    fn as_ref(&self) -> &[u8] {
        // SAFETY: allocation is live, initialized, and covers layout.size().
        // The zero-length pointer is non-null and aligned.
        unsafe { slice::from_raw_parts(self.pointer.as_ptr(), self.layout.size()) }
    }
}

impl AsMut<[u8]> for AlignedStorage {
    fn as_mut(&mut self) -> &mut [u8] {
        // SAFETY: same bounds as AsRef; &mut self provides exclusive access.
        unsafe { slice::from_raw_parts_mut(self.pointer.as_ptr(), self.layout.size()) }
    }
}

impl Drop for AlignedStorage {
    fn drop(&mut self) {
        if self.layout.size() != 0 {
            // SAFETY: this is the original live allocation and exact layout.
            unsafe { dealloc(self.pointer.as_ptr(), self.layout) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alignment_initialization_and_empty_layouts() {
        for size in [0, 1, 4097] {
            for align in [1, 64, 4096] {
                let layout = Layout::from_size_align(size, align).unwrap();
                let mut storage = GlobalHeap.allocate(layout).unwrap();
                assert_eq!(storage.as_ref().len(), size);
                assert_eq!(storage.as_ref().as_ptr() as usize % align, 0);
                assert!(storage.as_ref().iter().all(|&byte| byte == 0));
                if size != 0 {
                    storage.as_mut()[size - 1] = 42;
                    assert_eq!(storage.as_ref()[size - 1], 42);
                }
            }
        }
    }
}

/// A key scoped to one sharded pool.
#[cfg(feature = "aligned-pool")]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ShardedKey {
    shard: usize,
    key: mem_materia_core::GenerationKey,
}

#[cfg(feature = "aligned-pool")]
#[repr(align(64))]
struct PoolShard<T>(std::sync::Mutex<mem_materia_core::GenerationalPool<T>>);

/// Fixed-capacity typed pool with independent shard locks.
#[cfg(feature = "aligned-pool")]
pub struct ShardedGenerationalPool<T> {
    shards: alloc::vec::Vec<PoolShard<T>>,
    capacity: usize,
    cursor: core::sync::atomic::AtomicUsize,
}

#[cfg(feature = "aligned-pool")]
impl<T> ShardedGenerationalPool<T> {
    /// Preallocates all slots, distributing capacity evenly among shards.
    pub fn try_new(capacity: usize, shards: usize) -> Result<Self, mem_materia_core::PoolError> {
        let count = shards.max(1).min(capacity.max(1));
        let mut storage = alloc::vec::Vec::new();
        storage
            .try_reserve_exact(count)
            .map_err(|_| mem_materia_core::PoolError::Allocation)?;
        for index in 0..count {
            let size = capacity / count + usize::from(index < capacity % count);
            storage.push(PoolShard(std::sync::Mutex::new(
                mem_materia_core::GenerationalPool::try_new(size)?,
            )));
        }
        Ok(Self {
            shards: storage,
            capacity,
            cursor: core::sync::atomic::AtomicUsize::new(0),
        })
    }

    /// Returns the configured total capacity without locking any shard.
    pub fn capacity(&self) -> usize {
        self.capacity
    }

    /// Returns the number of independently synchronized shards.
    pub fn shard_count(&self) -> usize {
        self.shards.len()
    }

    /// Attempts insertion without allocating or waiting for busy shards.
    /// Returns the input if all shards are full or contended.
    pub fn try_insert(&self, value: T) -> Result<ShardedKey, T> {
        if self.capacity == 0 {
            return Err(value);
        }
        let count = self.shards.len();
        let start = if count == 1 {
            0
        } else {
            self.cursor
                .fetch_add(1, core::sync::atomic::Ordering::Relaxed)
        };
        self.try_insert_from(start, value)
    }

    /// Attempts insertion starting at a caller-selected shard.
    /// Stable worker hints avoid contention on the shared round-robin cursor.
    pub fn try_insert_from(&self, hint: usize, mut value: T) -> Result<ShardedKey, T> {
        if self.capacity == 0 {
            return Err(value);
        }
        let count = self.shards.len();
        let start = if hint < count {
            hint
        } else if count.is_power_of_two() {
            hint & (count - 1)
        } else {
            hint % count
        };
        for shard in (start..count).chain(0..start) {
            let mut pool = match self.shards[shard].0.try_lock() {
                Ok(pool) => pool,
                Err(std::sync::TryLockError::Poisoned(error)) => error.into_inner(),
                Err(std::sync::TryLockError::WouldBlock) => continue,
            };
            match pool.try_insert(value) {
                Ok(key) => return Ok(ShardedKey { shard, key }),
                Err(returned) => value = returned,
            }
        }
        Err(value)
    }

    /// Attempts removal without waiting for a contended shard.
    ///
    /// Returns Err(key) on contention, Ok(None) for a stale key.
    pub fn try_remove(&self, key: ShardedKey) -> Result<Option<T>, ShardedKey> {
        let Some(shard) = self.shards.get(key.shard) else {
            return Ok(None);
        };
        let mut pool = match shard.0.try_lock() {
            Ok(pool) => pool,
            Err(std::sync::TryLockError::Poisoned(error)) => error.into_inner(),
            Err(std::sync::TryLockError::WouldBlock) => return Err(key),
        };
        Ok(pool.remove(key.key))
    }

    /// Removes a current key, waiting only for its own shard.
    pub fn remove(&self, key: ShardedKey) -> Option<T> {
        self.shards
            .get(key.shard)?
            .0
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(key.key)
    }

    /// Attempts access without waiting for a busy shard.
    /// The callback must not call blocking pool operations: cross-shard lock cycles can deadlock.
    pub fn try_with<R>(
        &self,
        key: ShardedKey,
        f: impl FnOnce(&T) -> R,
    ) -> Result<Option<R>, ShardedKey> {
        let Some(shard) = self.shards.get(key.shard) else {
            return Ok(None);
        };
        let pool = match shard.0.try_lock() {
            Ok(pool) => pool,
            Err(std::sync::TryLockError::Poisoned(error)) => error.into_inner(),
            Err(std::sync::TryLockError::WouldBlock) => return Err(key),
        };
        Ok(pool.get(key.key).map(f))
    }

    /// Attempts exclusive access without waiting for a busy shard.
    /// The callback must not call blocking pool operations: cross-shard lock cycles can deadlock.
    pub fn try_with_mut<R>(
        &self,
        key: ShardedKey,
        f: impl FnOnce(&mut T) -> R,
    ) -> Result<Option<R>, ShardedKey> {
        let Some(shard) = self.shards.get(key.shard) else {
            return Ok(None);
        };
        let mut pool = match shard.0.try_lock() {
            Ok(pool) => pool,
            Err(std::sync::TryLockError::Poisoned(error)) => error.into_inner(),
            Err(std::sync::TryLockError::WouldBlock) => return Err(key),
        };
        Ok(pool.get_mut(key.key).map(f))
    }

    /// Accesses a current value while holding its shard lock.
    /// The callback must not call blocking pool operations: cross-shard lock cycles can deadlock.
    pub fn with<R>(&self, key: ShardedKey, f: impl FnOnce(&T) -> R) -> Option<R> {
        let pool = self
            .shards
            .get(key.shard)?
            .0
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        pool.get(key.key).map(f)
    }
}

#[cfg(all(test, feature = "aligned-pool"))]
mod sharded_tests {
    use super::*;

    #[test]
    fn shard_routing_accepts_wrapped_worker_hints() {
        for count in [1, 2, 3, 4, 7, 8] {
            let pool = ShardedGenerationalPool::try_new(count, count).unwrap();
            for hint in [0, count, count + 1, usize::MAX] {
                let key = pool.try_insert_from(hint, hint).unwrap();
                assert_eq!(key.shard, hint % count);
                assert_eq!(pool.remove(key), Some(hint));
            }
        }
    }

    #[test]
    fn zero_capacity_rejects_insertions() {
        let pool = ShardedGenerationalPool::try_new(0, 8).unwrap();
        assert_eq!(pool.capacity(), 0);
        assert_eq!(pool.try_insert(42), Err(42));
        assert_eq!(pool.try_insert_from(usize::MAX, 42), Err(42));
    }

    #[test]
    fn callback_panic_does_not_invalidate_pool() {
        let pool = ShardedGenerationalPool::try_new(1, 1).unwrap();
        let key = pool.try_insert(42).unwrap();
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            pool.try_with_mut(key, |value| {
                *value = 43;
                panic!("callback panic");
            })
        }));
        assert!(result.is_err());
        assert_eq!(pool.try_remove(key), Ok(Some(43)));
        let fresh = pool.try_insert(7).unwrap();
        assert_eq!(pool.try_remove(key), Ok(None));
        assert_eq!(pool.try_remove(fresh), Ok(Some(7)));
    }

    #[test]
    fn insertion_falls_back_to_other_shards() {
        let pool = ShardedGenerationalPool::try_new(3, 2).unwrap();
        assert_eq!(pool.shard_count(), 2);
        let guard = pool.shards[0].0.lock().unwrap();
        let key = pool.try_insert_from(0, 7).unwrap();
        assert_eq!(key.shard, 1);
        assert_eq!(pool.try_insert_from(0, 8), Err(8));
        drop(guard);
        let first = pool.try_insert_from(0, 8).unwrap();
        let second = pool.try_insert_from(0, 9).unwrap();
        assert_eq!(pool.try_insert_from(0, 10), Err(10));
        assert_eq!(pool.remove(first), Some(8));
        assert_eq!(pool.remove(second), Some(9));
        assert_eq!(pool.remove(key), Some(7));
    }

    #[test]
    fn nonblocking_access_checks_generation_and_contention() {
        let pool = ShardedGenerationalPool::try_new(1, 1).unwrap();
        let key = pool.try_insert(42).unwrap();
        let guard = pool.shards[0].0.lock().unwrap();
        assert_eq!(
            pool.try_with(key, |_| panic!("busy callback")),
            Err::<Option<()>, _>(key)
        );
        assert_eq!(
            pool.try_with_mut(key, |_| panic!("busy callback")),
            Err::<Option<()>, _>(key)
        );
        drop(guard);
        assert_eq!(
            pool.try_with_mut(key, |value| {
                *value += 1;
                *value
            }),
            Ok(Some(43))
        );
        assert_eq!(pool.try_with(key, |value| *value), Ok(Some(43)));
        assert_eq!(pool.remove(key), Some(43));
        let fresh = pool.try_insert(7).unwrap();
        assert_eq!(
            pool.try_with_mut(key, |_| panic!("stale callback")),
            Ok::<Option<()>, _>(None)
        );
        assert_eq!(pool.try_with(fresh, |value| *value), Ok(Some(7)));
    }

    #[test]
    fn nonblocking_remove_distinguishes_contention_and_stale_keys() {
        let pool = ShardedGenerationalPool::try_new(1, 1).unwrap();
        let key = pool.try_insert(42).unwrap();
        let guard = pool.shards[0].0.lock().unwrap();
        assert_eq!(pool.try_remove(key), Err(key));
        drop(guard);
        assert_eq!(pool.try_remove(key), Ok(Some(42)));
        assert_eq!(pool.try_remove(key), Ok(None));
    }

    #[test]
    #[ignore = "manual release-mode throughput measurement"]
    fn benchmark_sharded_churn() {
        for workers in [1, 2, 4, 8, 16] {
            for shards in [1, workers] {
                for hinted in [false, true] {
                    let pool = ShardedGenerationalPool::try_new(workers * 8, shards).unwrap();
                    let barrier = std::sync::Barrier::new(workers + 1);
                    let (elapsed, retries, mut samples) = std::thread::scope(|scope| {
                        let mut handles = alloc::vec::Vec::with_capacity(workers);
                        for worker in 0..workers {
                            let pool = &pool;
                            let barrier = &barrier;
                            handles.push(scope.spawn(move || {
                                let mut retries = 0u64;
                                let mut samples = alloc::vec::Vec::with_capacity(1000);
                                barrier.wait();
                                for step in 0..100_000 {
                                    let sampled = (step + worker * 17) % 100 == 0;
                                    let started = sampled.then(std::time::Instant::now);
                                    let mut value = step;
                                    let key = loop {
                                        let result = if hinted {
                                            pool.try_insert_from(worker, value)
                                        } else {
                                            pool.try_insert(value)
                                        };
                                        match result {
                                            Ok(key) => break key,
                                            Err(returned) => {
                                                value = returned;
                                                retries += 1;
                                                core::hint::spin_loop();
                                            }
                                        }
                                    };
                                    assert_eq!(pool.remove(key), Some(step));
                                    if let Some(started) = started {
                                        samples.push(started.elapsed().as_nanos());
                                    }
                                }
                                (retries, samples)
                            }));
                        }
                        let start = std::time::Instant::now();
                        barrier.wait();
                        let mut results = alloc::vec::Vec::with_capacity(workers);
                        for handle in handles {
                            results.push(handle.join().unwrap());
                        }
                        let elapsed = start.elapsed();
                        let mut retries = 0u64;
                        let mut samples = alloc::vec::Vec::with_capacity(workers * 1000);
                        for (count, mut local) in results {
                            retries += count;
                            samples.append(&mut local);
                        }
                        (elapsed, retries, samples)
                    });
                    samples.sort_unstable();
                    let percentile = |p: usize| samples[(samples.len() * p).div_ceil(100) - 1];
                    std::println!(
                        "workers={workers} shards={shards} hinted={hinted} pairs/s={:.0} retries/pair={:.4} p50={}ns p95={}ns p99={}ns",
                        (workers * 100_000) as f64 / elapsed.as_secs_f64(),
                        retries as f64 / (workers * 100_000) as f64,
                        percentile(50),
                        percentile(95),
                        percentile(99)
                    );
                }
            }
        }
    }

    #[test]
    fn concurrent_churn_with_worker_hints() {
        let pool = ShardedGenerationalPool::try_new(64, 8).unwrap();
        std::thread::scope(|scope| {
            for worker in 0..8 {
                let pool = &pool;
                scope.spawn(move || {
                    for step in 0..10_000 {
                        let mut value = (worker, step);
                        let key = loop {
                            match pool.try_insert_from(worker, value) {
                                Ok(key) => break key,
                                Err(returned) => {
                                    value = returned;
                                    std::thread::yield_now();
                                }
                            }
                        };
                        assert_eq!(pool.with(key, |value| *value), Some(value));
                        assert_eq!(pool.remove(key), Some(value));
                        assert_eq!(pool.remove(key), None);
                    }
                });
            }
        });
    }
}

/// Atomic key for a packed 32-bit payload slot. Scoped to its pool.
#[cfg(target_has_atomic = "64")]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct AtomicSlotKey {
    index: usize,
    generation: u32,
}

/// Fixed-capacity atomic storage for nonzero 32-bit payloads.
/// Each slot packs its generation and payload into one atomic word.
/// Exhausted generations retire their slot rather than wrapping.
#[cfg(target_has_atomic = "64")]
pub struct AtomicGenerationalPool {
    slots: alloc::vec::Vec<core::sync::atomic::AtomicU64>,
    occupied: alloc::vec::Vec<core::sync::atomic::AtomicU64>,
    full_words: alloc::vec::Vec<core::sync::atomic::AtomicU64>,
}

#[cfg(target_has_atomic = "64")]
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

#[cfg(all(test, target_has_atomic = "64"))]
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
