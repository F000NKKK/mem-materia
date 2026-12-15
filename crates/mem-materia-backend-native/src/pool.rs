//! Bounded fixed-layout slab allocation and exclusive slot leases.

use alloc::{sync::Arc, vec::Vec};
use core::{
    alloc::Layout,
    fmt, ptr, slice,
    sync::atomic::{AtomicUsize, Ordering},
};

use mem_materia_platform::StorageProvider;

use crate::{AlignedStorage, GlobalHeap};

const BITS: usize = usize::BITS as usize;

// Avoid false sharing between words when independent producers select
// different slot groups. This is a layout hint, not a platform ABI.
#[repr(align(64))]
struct BitmapWord(AtomicUsize);

/// Failure to construct or acquire from a bounded pool.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PoolError {
    /// The slab size or alignment exceeds the supported allocation layout.
    InvalidLayout,
    /// The underlying allocator could not allocate slab or bitmap storage.
    Allocation,
    /// No slot was claimed during the nonblocking scan.
    Exhausted,
    /// The requested layout differs from the fixed pool layout.
    LayoutMismatch,
}

impl fmt::Display for PoolError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidLayout => "pool slab layout overflow",
            Self::Allocation => "pool allocation failed",
            Self::Exhausted => "pool exhausted",
            Self::LayoutMismatch => "pool layout mismatch",
        })
    }
}

impl core::error::Error for PoolError {}

struct Inner {
    // This owner is only used for its raw pointer and final deallocation.
    // Never form a slice of the entire slab while leases can be live.
    slab: AlignedStorage,
    layout: Layout,
    stride: usize,
    capacity: usize,
    occupied: Vec<BitmapWord>,
}

impl Inner {
    fn pointer(&self, index: usize) -> *mut u8 {
        debug_assert!(index < self.capacity);
        self.slab.pointer.as_ptr().wrapping_add(index * self.stride)
    }

    #[inline]
    fn claim_from(&self, start: usize) -> Option<usize> {
        // Unusable bits in the last word are permanently marked occupied.
        // Scan every word at most once, wrapping around the preferred group.
        let words = self.occupied.iter().enumerate();
        for (index, word) in words.clone().skip(start).chain(words.take(start)) {
            let word = &word.0;
            let mut used = word.load(Ordering::Relaxed);
            loop {
                let free = !used;
                if free == 0 {
                    break;
                }
                let bit = free.trailing_zeros() as usize;
                match word.compare_exchange_weak(
                    used,
                    used | (1 << bit),
                    Ordering::Acquire,
                    Ordering::Relaxed,
                ) {
                    Ok(_) => return Some(index * BITS + bit),
                    Err(actual) => used = actual,
                }
            }
        }
        None
    }
}

/// A cloneable fixed-layout pool of aligned, zero-initialized byte regions.
///
/// Slots are reserved by an atomic bitmap. The slab remains allocated until
/// the final pool handle or lease is dropped. Acquisition is nonblocking:
/// a scan can fail under competition and does not guarantee fairness.
#[derive(Clone)]
pub struct AlignedPool(Arc<Inner>);

impl fmt::Debug for AlignedPool {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AlignedPool")
            .field("layout", &self.0.layout)
            .field("capacity", &self.0.capacity)
            .finish_non_exhaustive()
    }
}

impl AlignedPool {
    /// Preallocates exactly the configured number of fixed-layout slots.
    ///
    /// The stride includes alignment padding. No payload allocation is
    /// performed by successful checkout or release.
    pub fn new(layout: Layout, capacity: usize) -> Result<Self, PoolError> {
        let stride = layout.pad_to_align().size();
        let size = stride.checked_mul(capacity).ok_or(PoolError::InvalidLayout)?;
        let slab_layout =
            Layout::from_size_align(size, layout.align()).map_err(|_| PoolError::InvalidLayout)?;
        let words = capacity.div_ceil(BITS);
        let mut occupied = Vec::new();
        occupied
            .try_reserve_exact(words)
            .map_err(|_| PoolError::Allocation)?;
        occupied.resize_with(words, || BitmapWord(AtomicUsize::new(0)));
        let remainder = capacity % BITS;
        if remainder != 0 {
            let valid = usize::MAX >> (BITS - remainder);
            *occupied.last_mut().expect("partial word").0.get_mut() = !valid;
        }
        let slab = GlobalHeap
            .allocate(slab_layout)
            .map_err(|_| PoolError::Allocation)?;
        Ok(Self(Arc::new(Inner {
            slab,
            layout,
            stride,
            capacity,
            occupied,
        })))
    }

    /// The exact layout exposed by each lease.
    pub fn layout(&self) -> Layout {
        self.0.layout
    }

    /// Total logical number of slots.
    pub fn capacity(&self) -> usize {
        self.0.capacity
    }

    /// Size of the allocated slab, including alignment padding.
    pub fn slab_bytes(&self) -> usize {
        self.0.stride * self.0.capacity
    }

    /// Attempts to reserve one slot and zeroes its visible bytes.
    ///
    /// No fallback to the global heap occurs when all scanned slots are
    /// occupied. Previously released data is not exposed to the new owner.
    pub fn try_acquire(&self) -> Result<PoolLease, PoolError> {
        let index = self.0.claim_from(0).ok_or(PoolError::Exhausted)?;
        Ok(self.make_lease(index))
    }

    /// Attempts to acquire starting in the bitmap word containing the hint.
    ///
    /// The preferred slot wraps modulo capacity. All words are eligible;
    /// this is a search hint, not a partition, reservation or fairness
    /// guarantee. Independent producers can use different word-sized groups
    /// to reduce contention without allocating per-producer state.
    pub fn try_acquire_near(&self, preferred_slot: usize) -> Result<PoolLease, PoolError> {
        if self.0.capacity == 0 {
            return Err(PoolError::Exhausted);
        }
        let start = (preferred_slot % self.0.capacity) / BITS;
        let index = self.0.claim_from(start).ok_or(PoolError::Exhausted)?;
        Ok(self.make_lease(index))
    }

    #[inline]
    fn make_lease(&self, index: usize) -> PoolLease {
        let lease = PoolLease {
            inner: Arc::clone(&self.0),
            index,
        };
        // SAFETY: the successful CAS exclusively owns this slot, which is
        // disjoint from all other nonempty slots. Acquire synchronizes with
        // prior release; layout and slab bounds were checked at construction.
        unsafe {
            ptr::write_bytes(lease.pointer(), 0, lease.inner.layout.size());
        }
        lease
    }
}

impl StorageProvider for AlignedPool {
    type Storage = PoolLease;
    type Error = PoolError;

    fn allocate(&self, layout: Layout) -> Result<PoolLease, PoolError> {
        if layout != self.layout() {
            return Err(PoolError::LayoutMismatch);
        }
        self.try_acquire()
    }
}

/// An exclusive slot owner that keeps its slab alive independently of the pool.
///
/// Moving it transfers the slot credit. Dropping it releases that credit
/// exactly once. Mutable byte access requires exclusive access to the lease.
pub struct PoolLease {
    inner: Arc<Inner>,
    index: usize,
}

impl PoolLease {
    fn pointer(&self) -> *mut u8 {
        self.inner.pointer(self.index)
    }
}

impl fmt::Debug for PoolLease {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PoolLease")
            .field("layout", &self.inner.layout)
            .field("slot", &self.index)
            .finish_non_exhaustive()
    }
}

impl AsRef<[u8]> for PoolLease {
    fn as_ref(&self) -> &[u8] {
        // SAFETY: the owned bit reserves initialized storage for this lease.
        // The lifetime of the returned slice is bounded by the lease borrow.
        unsafe { slice::from_raw_parts(self.pointer(), self.inner.layout.size()) }
    }
}

impl AsMut<[u8]> for PoolLease {
    fn as_mut(&mut self) -> &mut [u8] {
        // SAFETY: this is the only owner of the nonempty slot, and &mut
        // prevents any overlapping borrow through this lease.
        unsafe { slice::from_raw_parts_mut(self.pointer(), self.inner.layout.size()) }
    }
}

impl Drop for PoolLease {
    fn drop(&mut self) {
        let bit = 1 << (self.index % BITS);
        let previous = self.inner.occupied[self.index / BITS]
            .0
            .fetch_and(!bit, Ordering::Release);
        debug_assert_ne!(previous & bit, 0, "lease released twice");
    }
}
