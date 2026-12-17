//! Aligned byte storage backed by Rust's global allocator.
#![no_std]
#![deny(unsafe_op_in_unsafe_fn)]
#![warn(missing_docs)]

extern crate alloc;
#[cfg(any(
    feature = "runtime-dispatch",
    feature = "aligned-pool",
    feature = "sharded-pool"
))]
extern crate std;

#[cfg(feature = "runtime-dispatch")]
pub mod hardware;

#[cfg(feature = "aligned-pool")]
mod aligned_pool;
#[cfg(feature = "aligned-pool")]
pub use aligned_pool::{AlignedLease, AlignedPool};

#[cfg(target_has_atomic = "64")]
mod atomic_slots;
#[cfg(target_has_atomic = "64")]
pub use atomic_slots::{AtomicGenerationalPool, AtomicSlotKey};
#[cfg(target_has_atomic = "64")]
mod atomic_typed;
#[cfg(target_has_atomic = "64")]
pub use atomic_typed::{
    AtomicReadLease, AtomicRemoveReservation, AtomicTypedKey, AtomicTypedPool, SlotBusy,
};

#[cfg(feature = "sharded-pool")]
mod sharded_slots;
#[cfg(feature = "sharded-pool")]
pub use sharded_slots::{ShardedGenerationalPool, ShardedKey};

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
