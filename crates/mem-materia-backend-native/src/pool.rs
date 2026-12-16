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

mod bits;
#[cfg(feature = "runtime-dispatch")]
mod dispatch;
mod zero;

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
    /// A consumer requires nonzero slot size, but the pool has empty slots.
    EmptySlot,
    /// A consumer requires at least one slot, but the pool has zero capacity.
    EmptyPool,
}

impl fmt::Display for PoolError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidLayout => "pool slab layout overflow",
            Self::Allocation => "pool allocation failed",
            Self::Exhausted => "pool exhausted",
            Self::LayoutMismatch => "pool layout mismatch",
            Self::EmptySlot => "pool slot size is zero",
            Self::EmptyPool => "pool capacity is zero",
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
    #[cfg(feature = "runtime-dispatch")]
    selector: dispatch::Selector,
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

    // Reserve up to limit bits from one word with a single successful CAS.
    fn claim_batch(&self, start: usize, limit: usize) -> Option<(usize, usize)> {
        let words = self.occupied.iter().enumerate();
        for (index, word) in words.clone().skip(start).chain(words.take(start)) {
            let word = &word.0;
            let mut used = word.load(Ordering::Relaxed);
            loop {
                let free = !used;
                if free == 0 {
                    break;
                }
                #[cfg(feature = "runtime-dispatch")]
                let selected = self.selector.select(free, limit);
                #[cfg(not(feature = "runtime-dispatch"))]
                let selected = bits::select(free, limit);
                match word.compare_exchange_weak(
                    used,
                    used | selected,
                    Ordering::Acquire,
                    Ordering::Relaxed,
                ) {
                    Ok(_) => return Some((index, selected)),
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
        self.release_mask(index / BITS, bit);
    }

    fn release_mask(&self, word: usize, mask: usize) {
        let previous = self.occupied[word].0.fetch_and(!mask, Ordering::Release);
        debug_assert_eq!(previous & mask, mask, "lease released twice");
    }
}

/// A cloneable fixed-layout pool of aligned, zero-initialized byte regions.
///
/// Slots are reserved by an atomic bitmap. The slab remains allocated until
/// the final pool handle or lease is dropped. Acquisition is nonblocking:
/// a scan can fail under competition and does not guarantee fairness.
#[derive(Clone)]
pub struct SlabPool(Arc<Inner>);

impl fmt::Debug for SlabPool {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SlabPool")
            .field("layout", &self.0.layout)
            .field("capacity", &self.0.capacity)
            .finish_non_exhaustive()
    }
}

impl SlabPool {
    /// Preallocates exactly the configured number of fixed-layout slots.
    ///
    /// The stride includes alignment padding. No payload allocation is
    /// performed by successful checkout or release.
    pub fn new(layout: Layout, capacity: usize) -> Result<Self, PoolError> {
        #[cfg(feature = "runtime-dispatch")]
        {
            Self::new_with_disabled(layout, capacity, crate::hardware::Capability::NONE)
        }
        #[cfg(not(feature = "runtime-dispatch"))]
        {
            Self::build(layout, capacity)
        }
    }

    /// Constructs a pool with selected optional hardware paths disabled.
    ///
    /// The mask can only remove detected capabilities, never enable an
    /// unsupported instruction. This policy does not alter instruction
    /// requirements explicitly enabled when compiling the whole binary.
    #[cfg(feature = "runtime-dispatch")]
    pub fn new_with_disabled(
        layout: Layout,
        capacity: usize,
        disabled: crate::hardware::Capability,
    ) -> Result<Self, PoolError> {
        Self::build(layout, capacity, dispatch::Selector::detect(disabled))
    }

    /// Reports the optional capability selected for batch reservation.
    ///
    /// NONE means no separately dispatched hardware kernel. It does not
    /// describe every instruction the compiler may emit for this target.
    #[cfg(feature = "runtime-dispatch")]
    pub fn batch_capability(&self) -> crate::hardware::Capability {
        self.0.selector.required()
    }

    fn build(
        layout: Layout,
        capacity: usize,
        #[cfg(feature = "runtime-dispatch")] selector: dispatch::Selector,
    ) -> Result<Self, PoolError> {
        let stride = layout.pad_to_align().size();
        let size = stride
            .checked_mul(capacity)
            .ok_or(PoolError::InvalidLayout)?;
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
            #[cfg(feature = "runtime-dispatch")]
            selector,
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

    /// Validates that this pool can provide nonempty buffers.
    ///
    /// Empty pools remain valid for consumers that do not require payload storage.
    pub fn validate_nonempty(&self) -> Result<(), PoolError> {
        if self.layout().size() == 0 {
            return Err(PoolError::EmptySlot);
        }
        if self.capacity() == 0 {
            return Err(PoolError::EmptyPool);
        }
        Ok(())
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

    /// Reserves up to limit slots in a single bitmap word.
    ///
    /// The actual batch may be smaller than requested. Zero limit returns
    /// an empty batch even for an empty pool. Slots are zeroed as yielded,
    /// and unused reservations are returned together when the batch drops.
    pub fn try_borrow_batch(&self, limit: usize) -> Result<BorrowedBatch<'_>, PoolError> {
        self.batch_from(0, limit)
    }

    /// Reserves a batch starting at the word containing the preferred slot.
    ///
    /// The search wraps across the entire pool; one batch never spans words.
    pub fn try_borrow_batch_near(
        &self,
        preferred_slot: usize,
        limit: usize,
    ) -> Result<BorrowedBatch<'_>, PoolError> {
        if limit == 0 {
            return self.batch_from(0, 0);
        }
        self.batch_from(self.0.preferred_word(preferred_slot)?, limit)
    }

    /// Borrows a group of slots that are initialized and released together.
    ///
    /// The group contains at most limit slots from one bitmap word. Its
    /// chunks borrow the group and cannot outlive it. Zero limit is valid.
    pub fn try_borrow_group(&self, limit: usize) -> Result<BorrowedGroup<'_>, PoolError> {
        self.try_borrow_batch(limit).map(BorrowedBatch::into_group)
    }

    /// Borrows a group, starting the search at the preferred slot's word.
    pub fn try_borrow_group_near(
        &self,
        preferred_slot: usize,
        limit: usize,
    ) -> Result<BorrowedGroup<'_>, PoolError> {
        self.try_borrow_batch_near(preferred_slot, limit)
            .map(BorrowedBatch::into_group)
    }

    fn batch_from(&self, start: usize, limit: usize) -> Result<BorrowedBatch<'_>, PoolError> {
        let (word, remaining) = if limit == 0 {
            (0, 0)
        } else {
            self.0
                .claim_batch(start, limit)
                .ok_or(PoolError::Exhausted)?
        };
        Ok(BorrowedBatch {
            pool: self,
            word,
            remaining,
        })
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

impl StorageProvider for SlabPool {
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
    pool: &'a SlabPool,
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
            slice::from_raw_parts_mut(self.pool.0.pointer(self.index), self.pool.0.layout.size())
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

/// An allocation-free iterator over a reserved group of exclusive slots.
///
/// Yielded leases are independent of the batch and may be promoted to owned
/// leases. Dropping this iterator releases only its unconsumed reservations.
#[derive(Debug)]
pub struct BorrowedBatch<'a> {
    pool: &'a SlabPool,
    word: usize,
    remaining: usize,
}

impl<'a> BorrowedBatch<'a> {
    /// Initializes and transfers all unconsumed slots to one group owner.
    ///
    /// Previously yielded leases remain independent. The group returns
    /// its entire mask in one atomic operation when dropped.
    pub fn into_group(mut self) -> BorrowedGroup<'a> {
        let group = BorrowedGroup {
            pool: self.pool,
            word: self.word,
            mask: core::mem::take(&mut self.remaining),
        };
        // SAFETY: the group exclusively owns every selected slot.
        // None of its bytes has been exposed yet. Bounds are guaranteed
        // by construction and the bitmap's permanently occupied tail.
        unsafe {
            zero::zero_mask(
                group.pool.0.slab.pointer.as_ptr(),
                group.pool.0.stride,
                group.pool.0.layout.size(),
                group.word * BITS,
                group.mask,
            );
        }
        group
    }
}

impl<'a> Iterator for BorrowedBatch<'a> {
    type Item = BorrowedPoolLease<'a>;

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        if self.remaining == 0 {
            return None;
        }
        let bit = self.remaining.trailing_zeros() as usize;
        self.remaining &= self.remaining - 1;
        let index = self.word * BITS + bit;
        let lease = BorrowedPoolLease {
            pool: self.pool,
            index,
        };
        // SAFETY: this bit was reserved by the batch and is now exclusively
        // owned by the returned lease. No bytes have been exposed yet.
        unsafe { self.pool.0.zero_slot(index) };
        Some(lease)
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let count = self.remaining.count_ones() as usize;
        (count, Some(count))
    }
}

impl ExactSizeIterator for BorrowedBatch<'_> {}
impl core::iter::FusedIterator for BorrowedBatch<'_> {}

impl Drop for BorrowedBatch<'_> {
    fn drop(&mut self) {
        if self.remaining != 0 {
            self.pool.0.release_mask(self.word, self.remaining);
        }
    }
}

/// A group of initialized slots that share one reservation lifetime.
///
/// Chunk references cannot outlive the group. Dropping the group releases
/// every reserved slot with one atomic mask update, without cloning Arc.
#[derive(Debug)]
pub struct BorrowedGroup<'a> {
    pool: &'a SlabPool,
    word: usize,
    mask: usize,
}

struct SlotIndices {
    base: usize,
    remaining: usize,
}

impl Iterator for SlotIndices {
    type Item = usize;

    fn next(&mut self) -> Option<usize> {
        if self.remaining == 0 {
            return None;
        }
        let bit = self.remaining.trailing_zeros() as usize;
        self.remaining &= self.remaining - 1;
        Some(self.base + bit)
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let count = self.remaining.count_ones() as usize;
        (count, Some(count))
    }
}

impl ExactSizeIterator for SlotIndices {}
impl core::iter::FusedIterator for SlotIndices {}

impl BorrowedGroup<'_> {
    fn indices(&self) -> SlotIndices {
        SlotIndices {
            base: self.word * BITS,
            remaining: self.mask,
        }
    }

    /// Number of initialized slots owned by this group.
    pub fn len(&self) -> usize {
        self.mask.count_ones() as usize
    }

    /// Whether the group owns no slots.
    pub fn is_empty(&self) -> bool {
        self.mask == 0
    }

    /// Borrows initialized chunks in ascending slot order.
    pub fn chunks(&self) -> impl ExactSizeIterator<Item = &[u8]> + core::iter::FusedIterator + '_ {
        let inner = &self.pool.0;
        self.indices().map(move |index| {
            // SAFETY: every index belongs to this live initialized group.
            unsafe { inner.slot_ref(index) }
        })
    }

    /// Mutably borrows disjoint initialized chunks in ascending slot order.
    ///
    /// Multiple yielded chunks may be used simultaneously. The group
    /// remains exclusively borrowed until all those references expire.
    pub fn chunks_mut(
        &mut self,
    ) -> impl ExactSizeIterator<Item = &mut [u8]> + core::iter::FusedIterator + '_ {
        let inner = &self.pool.0;
        self.indices().map(move |index| {
            // SAFETY: the iterator consumes each reserved bit once, and
            // nonempty slots are disjoint. The exclusive group borrow
            // prevents another iterator or release while slices are live.
            unsafe { slice::from_raw_parts_mut(inner.pointer(index), inner.layout.size()) }
        })
    }
}

impl Drop for BorrowedGroup<'_> {
    fn drop(&mut self) {
        if self.mask != 0 {
            self.pool.0.release_mask(self.word, self.mask);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn borrowed_checkout_does_not_change_arc_count() {
        let pool = SlabPool::new(Layout::from_size_align(64, 64).unwrap(), 1).unwrap();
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

#[cfg(test)]
mod nonempty_validation_tests {
    use super::*;

    #[test]
    fn distinguishes_empty_slot_and_zero_capacity() {
        let empty_slot = SlabPool::new(Layout::from_size_align(0, 64).unwrap(), 1).unwrap();
        let empty_pool = SlabPool::new(Layout::from_size_align(64, 64).unwrap(), 0).unwrap();
        let usable = SlabPool::new(Layout::from_size_align(64, 64).unwrap(), 1).unwrap();
        assert_eq!(empty_slot.validate_nonempty(), Err(PoolError::EmptySlot));
        assert_eq!(empty_pool.validate_nonempty(), Err(PoolError::EmptyPool));
        assert_eq!(usable.validate_nonempty(), Ok(()));
        let _lease = usable.try_acquire().unwrap();
        assert_eq!(usable.validate_nonempty(), Ok(()));
        assert!(matches!(usable.try_acquire(), Err(PoolError::Exhausted)));
    }
}
