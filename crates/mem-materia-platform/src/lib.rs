//! Explicit storage allocation capabilities.
#![no_std]
#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub mod hardware;
pub use hardware::{Capability, CapabilityProvider, DescribedSet};

use core::alloc::Layout;

/// Provider of initialized byte storage.
///
/// A successful allocation must expose exactly `layout.size()` bytes,
/// aligned to `layout.align()`. The region remains stable until its
/// owner is dropped. The owner releases storage using its original
/// allocator or lease; no runtime or OS contract is imposed here.
pub trait StorageProvider {
    /// Exclusively owned initialized region.
    type Storage: AsRef<[u8]> + AsMut<[u8]>;
    /// Allocation failure.
    type Error;

    /// Allocates zero-initialized storage using the requested layout.
    fn allocate(&self, layout: Layout) -> Result<Self::Storage, Self::Error>;
}
