//! Portable byte ownership and range operations.
#![no_std]
#![forbid(unsafe_code)]
#![warn(missing_docs)]

extern crate alloc;

mod buffer;
mod chain;

pub use buffer::{Buffer, RangeError, Segment, SharedBuffer};
pub use chain::{BufferChain, Cursor};
