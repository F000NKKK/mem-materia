//! Portable memory ownership, byte ranges and reusable typed storage.
#![no_std]
#![forbid(unsafe_code)]
#![warn(missing_docs)]

extern crate alloc;

mod buffer;
mod chain;
mod slab;

pub use buffer::{Buffer, RangeError, Segment, SharedBuffer};
pub use chain::{BufferChain, ChainPushError, Cursor};
pub use slab::{GenerationKey, GenerationalPool, GenerationalSlab, Slab};

/// Failure to construct or acquire from a bounded pool.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PoolError {
    /// The payload budget or pool metadata exceeds the supported allocation layout.
    InvalidLayout,
    /// The underlying allocator could not allocate pool storage or metadata.
    Allocation,
    /// No slot was available within the pool or index limit.
    Exhausted,
    /// The requested layout differs from the fixed pool layout.
    LayoutMismatch,
    /// A consumer requires nonzero slot size, but the pool has empty slots.
    EmptySlot,
    /// A consumer requires at least one slot, but the pool has zero capacity.
    EmptyPool,
}

impl core::fmt::Display for PoolError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(match self {
            Self::InvalidLayout => "pool layout overflow",
            Self::Allocation => "pool allocation failed",
            Self::Exhausted => "pool exhausted",
            Self::LayoutMismatch => "pool layout mismatch",
            Self::EmptySlot => "pool slot size is zero",
            Self::EmptyPool => "pool capacity is zero",
        })
    }
}

impl core::error::Error for PoolError {}
