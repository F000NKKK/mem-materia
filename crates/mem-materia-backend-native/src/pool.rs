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

    fn preferred_word(&self, preferred_slot: usize) -> Result<usize, PoolError> {
        if self.capacity == 0 {
            return Err(PoolError::Exhausted);
        }
        Ok((preferred_slot % self.capacity) / BITS)
    }

    // Private caller must own the bit for index and have no live byte views.
    unsafe fn zero_slot(&self, index: usize) {
        // SAFETY: the caller holds exclusive ownership of the slot, and
        // layout and slab bounds were checked at construction.
        unsafe { ptr::write_bytes(self.pointer(index), 0, self.layout.size()) };
    }

    // Private caller must own an initialized slot for the entire borrow.
    unsafe fn slot_ref(&self, index: usize) -> &[u8] {
        // SAFETY: the caller keeps the initialized slot reserved.
        unsafe { slice::from_raw_parts(self.pointer(index), self.layout.size()) }
    }

    fn release(&self, index: usize) {
        let bit = 1 << (index % BITS);
        let previous = self.occupied[index / BITS]
            .0
            .fetch_and(!bit, Ordering::Release);
        debug_assert_ne!(previous & bit, 0, "lease released twice");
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
        let start = self.0.preferred_word(preferred_slot)?;
        let index = self.0.claim_from(start).ok_or(PoolError::Exhausted)?;
        Ok(self.make_lease(index))
    }

    /// Borrows a slot without incrementing the pool's Arc strong count.
    ///
    /// The lease cannot outlive this pool handle. It can move between scoped
    /// threads and be used as a buffer owner within that lifetime.
    pub fn try_borrow(&self) -> Result<BorrowedPoolLease<'_>, PoolError> {
        self.borrow_from(0)
    }

    /// Borrows a slot starting at the bitmap word containing the hint.
    ///
    /// Like try_acquire_near, this is a search hint, not a reservation.
    pub fn try_borrow_near(
        &self,
        preferred_slot: usize,
    ) -> Result<BorrowedPoolLease<'_>, PoolError> {
        self.borrow_from(self.0.preferred_word(preferred_slot)?)
    }

    #[inline]
    fn borrow_from(&self, start: usize) -> Result<BorrowedPoolLease<'_>, PoolError> {
        let index = self.0.claim_from(start).ok_or(PoolError::Exhausted)?;
        let lease = BorrowedPoolLease { pool: self, index };
        // SAFETY: the acquired bit belongs exclusively to this lease.
        unsafe { self.0.zero_slot(index) };
        Ok(lease)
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
        unsafe { lease.inner.zero_slot(index) };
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
        unsafe { self.inner.slot_ref(self.index) }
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
        self.inner.release(self.index);
    }
}


/// Exclusive slot ownership borrowed from an existing pool handle.
///
/// Acquiring and dropping this lease do not touch the Arc strong count.
/// Use an owned PoolLease instead when the buffer must outlive the handle.
pub struct BorrowedPoolLease<'a> {
    pool: &'a AlignedPool,
    index: usize,
}

impl fmt::Debug for BorrowedPoolLease<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BorrowedPoolLease")
            .field("layout", &self.pool.layout())
            .field("slot", &self.index)
            .finish_non_exhaustive()
    }
}

impl AsRef<[u8]> for BorrowedPoolLease<'_> {
    fn as_ref(&self) -> &[u8] {
        // SAFETY: the bit is reserved and initialized until this lease drops.
        unsafe { self.pool.0.slot_ref(self.index) }
    }
}

impl AsMut<[u8]> for BorrowedPoolLease<'_> {
    fn as_mut(&mut self) -> &mut [u8] {
        // SAFETY: the lease exclusively owns the slot. Its mutable borrow
        // excludes other views through this lease; other slots are disjoint.
        unsafe {
            slice::from_raw_parts_mut(
                self.pool.0.pointer(self.index),
                self.pool.0.layout.size(),
            )
        }
    }
}

impl Drop for BorrowedPoolLease<'_> {
    fn drop(&mut self) {
        self.pool.0.release(self.index);
    }
}

impl BorrowedPoolLease<'_> {
    /// Transfers the same slot credit to an independently owned lease.
    ///
    /// Clones the pool Arc once, without zeroing, copying or freeing the slot.
    pub fn into_owned(self) -> PoolLease {
        let owned = PoolLease {
            inner: Arc::clone(&self.pool.0),
            index: self.index,
        };
        // The owned lease now releases the bit instead of the borrowed one.
        core::mem::forget(self);
        owned
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn borrowed_checkout_does_not_change_arc_count() {
        let pool = AlignedPool::new(Layout::from_size_align(64, 64).unwrap(), 1).unwrap();
        for _ in 0..128 {
            let lease = pool.try_borrow().unwrap();
            assert_eq!(Arc::strong_count(&pool.0), 1);
            drop(lease);
            assert_eq!(Arc::strong_count(&pool.0), 1);
        }
        let owned = pool.try_borrow().unwrap().into_owned();
        assert_eq!(Arc::strong_count(&pool.0), 2);
        drop(owned);
        assert_eq!(Arc::strong_count(&pool.0), 1);
    }
}
