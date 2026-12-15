//! Runtime-independent memory primitives and optional storage providers.
#![no_std]
#![forbid(unsafe_code)]
#![warn(missing_docs)]

/// Aligned storage backed by the global allocator.
#[cfg(feature = "native")]
pub use mem_materia_backend_native as native;
pub use mem_materia_core::*;
/// Platform-independent storage allocation contracts.
pub use mem_materia_platform as platform;
