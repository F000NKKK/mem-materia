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
        storage.try_reserve_exact(count).map_err(|_| mem_materia_core::PoolError::Allocation)?;
        for index in 0..count {
            let size = capacity / count + usize::from(index < capacity % count);
            storage.push(PoolShard(std::sync::Mutex::new(mem_materia_core::GenerationalPool::try_new(size)?)));
        }
        Ok(Self { shards: storage, capacity, cursor: core::sync::atomic::AtomicUsize::new(0) })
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
            self.cursor.fetch_add(1, core::sync::atomic::Ordering::Relaxed)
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
        let start = if hint < count { hint } else if count.is_power_of_two() { hint & (count - 1) } else { hint % count };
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
        self.shards.get(key.shard)?.0.lock().unwrap_or_else(|error| error.into_inner()).remove(key.key)
    }

    /// Attempts access without waiting for a busy shard.
    /// The callback must not call blocking pool operations: cross-shard lock cycles can deadlock.
    pub fn try_with<R>(&self, key: ShardedKey, f: impl FnOnce(&T) -> R) -> Result<Option<R>, ShardedKey> {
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
    pub fn try_with_mut<R>(&self, key: ShardedKey, f: impl FnOnce(&mut T) -> R) -> Result<Option<R>, ShardedKey> {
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
        let pool = self.shards.get(key.shard)?.0.lock().unwrap_or_else(|error| error.into_inner());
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
        assert_eq!(pool.try_with(key, |_| panic!("busy callback")), Err::<Option<()>, _>(key));
        assert_eq!(pool.try_with_mut(key, |_| panic!("busy callback")), Err::<Option<()>, _>(key));
        drop(guard);
        assert_eq!(pool.try_with_mut(key, |value| { *value += 1; *value }), Ok(Some(43)));
        assert_eq!(pool.try_with(key, |value| *value), Ok(Some(43)));
        assert_eq!(pool.remove(key), Some(43));
        let fresh = pool.try_insert(7).unwrap();
        assert_eq!(pool.try_with_mut(key, |_| panic!("stale callback")), Ok::<Option<()>, _>(None));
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
                    std::println!("workers={workers} shards={shards} hinted={hinted} pairs/s={:.0} retries/pair={:.4} p50={}ns p95={}ns p99={}ns", (workers * 100_000) as f64 / elapsed.as_secs_f64(), retries as f64 / (workers * 100_000) as f64, percentile(50), percentile(95), percentile(99));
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
