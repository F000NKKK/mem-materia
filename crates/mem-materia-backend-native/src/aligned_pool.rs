//! Bounded reuse of the native aligned heap allocation.
#![forbid(unsafe_code)]

use alloc::{
    sync::{Arc, Weak},
    vec::Vec,
};
use core::{alloc::Layout, num::NonZeroUsize};
use std::sync::{Mutex, MutexGuard, PoisonError};

use mem_materia_platform::StorageProvider;

use crate::{AlignedStorage, AllocationError, GlobalHeap, PoolError};

/// A fixed-layout pool of initialized allocations with a hard slot limit.
///
/// Checked-out and idle buffers, as well as allocations in progress, all
/// occupy a slot. The pool never waits for a slot to become available. An
/// outstanding lease stays valid when the pool is dropped and releases its
/// allocation normally instead of caching storage with no owner.
pub struct AlignedPool {
    inner: Arc<Inner>,
}

struct Inner {
    layout: Layout,
    limit: NonZeroUsize,
    state: Mutex<State>,
}

struct State {
    idle: Vec<AlignedStorage>,
    // Counts checked-out, idle, allocating and reclaiming buffers.
    committed: usize,
}

impl Inner {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Exclusive initialized storage that returns its allocation to a live pool.
///
/// The original address and alignment remain stable while this owner exists.
/// It can be moved to another thread or used as a canonical buffer owner.
#[derive(Debug)]
pub struct AlignedLease {
    storage: Option<AlignedStorage>,
    pool: Weak<Inner>,
}

impl AlignedPool {
    /// Reserves descriptor space, but does not allocate any payload storage.
    /// Fails if the pool's total payload limit cannot be represented or its
    /// descriptor reservation cannot be satisfied.
    pub fn new(layout: Layout, limit: NonZeroUsize) -> Result<Self, AllocationError> {
        Self::try_new(layout, limit).map_err(|_| AllocationError)
    }

    /// Constructs a lazy pool with a typed configuration or allocation error.
    ///
    /// Returns [`PoolError::InvalidLayout`] if the payload budget or descriptor
    /// layout cannot be represented, and [`PoolError::Allocation`] if the
    /// descriptor allocation fails. No payload storage is allocated.
    pub fn try_new(layout: Layout, limit: NonZeroUsize) -> Result<Self, PoolError> {
        layout
            .size()
            .checked_mul(limit.get())
            .ok_or(PoolError::InvalidLayout)?;
        Layout::array::<AlignedStorage>(limit.get()).map_err(|_| PoolError::InvalidLayout)?;
        let mut idle = Vec::new();
        idle.try_reserve_exact(limit.get())
            .map_err(|_| PoolError::Allocation)?;
        Ok(Self {
            inner: Arc::new(Inner {
                layout,
                limit,
                state: Mutex::new(State { idle, committed: 0 }),
            }),
        })
    }

    /// Maximum total visible payload bytes, excluding allocator and pool metadata.
    pub fn max_payload_bytes(&self) -> usize {
        self.inner.layout.size() * self.inner.limit.get()
    }

    /// Takes zeroed aligned storage, returning `Ok(None)` at capacity.
    ///
    /// Reused bytes are zeroed before they are exposed. Allocation and
    /// zeroing both happen without holding the pool mutex.
    pub fn try_acquire(&self) -> Result<Option<AlignedLease>, AllocationError> {
        let cached = {
            let mut state = self.inner.lock();
            if let Some(storage) = state.idle.pop() {
                Some(storage)
            } else {
                if state.committed == self.inner.limit.get() {
                    return Ok(None);
                }
                state.committed += 1;
                None
            }
        };
        let storage = match cached {
            Some(mut storage) => {
                storage.as_mut().fill(0);
                storage
            }
            None => match GlobalHeap.allocate(self.inner.layout) {
                Ok(storage) => storage,
                Err(error) => {
                    self.inner.lock().committed -= 1;
                    return Err(error);
                }
            },
        };
        Ok(Some(AlignedLease {
            storage: Some(storage),
            pool: Arc::downgrade(&self.inner),
        }))
    }

    /// Frees idle allocations and returns the number reclaimed.
    ///
    /// Does not touch outstanding leases. Concurrent returns may leave some
    /// storage idle after this call. A slot remains charged until its allocation
    /// has actually been released, so concurrent acquisition cannot overshoot.
    pub fn reclaim_idle(&self) -> usize {
        let limit = self.inner.lock().idle.len();
        let mut reclaimed = 0;
        for _ in 0..limit {
            let storage = self.inner.lock().idle.pop();
            let Some(storage) = storage else { break };
            drop(storage);
            self.inner.lock().committed -= 1;
            reclaimed += 1;
        }
        reclaimed
    }
}

impl AsRef<[u8]> for AlignedLease {
    fn as_ref(&self) -> &[u8] {
        self.storage.as_ref().expect("lease owns storage").as_ref()
    }
}

impl AsMut<[u8]> for AlignedLease {
    fn as_mut(&mut self) -> &mut [u8] {
        self.storage.as_mut().expect("lease owns storage").as_mut()
    }
}

impl Drop for AlignedLease {
    fn drop(&mut self) {
        if let (Some(storage), Some(pool)) = (self.storage.take(), self.pool.upgrade()) {
            // Space for every slot's descriptor was reserved during construction.
            pool.lock().idle.push(storage);
        }
    }
}
