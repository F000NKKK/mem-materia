# Changelog

All notable changes to Mem Materia are documented here. All workspace
packages share a release version.

## [Unreleased]

## [0.5.0] - Unreleased

### Added

- Add portable `Slab`, `GenerationalSlab`, `GenerationKey`, and the
  fixed-capacity `GenerationalPool`. Native storage also exposes sharded
  typed and atomic nonzero-32-bit payload pools. Select the sharded typed
  pool with `sharded-pool`; it does not pull in `aligned-pool`.
- Allow generational insertion to return the new slot directly, and consume
  a slab in index order without allocating or collecting its keys. Bounded
  and sharded typed pools support the same ownership transfer; the sharded
  iterator visits live slots in shard order without acquiring locks.
- Add blocking scoped mutable access to sharded typed values through
  `with_mut`; retain shared and exclusive callback borrows without exposing
  references beyond the shard lock. Callbacks must not re-enter blocking
  pool operations.
- Add native `AtomicTypedPool<T>` for 64-bit atomic targets. Shared leases and
  scoped mutable borrows protect live values without a mutex. Removal reports
  contention while a slot is borrowed; a removal reservation can prevent new
  readers from entering while existing leases drain.

### Testing

- Verify blocking and nonblocking mutable callbacks preserve generation
  checks, reject contended access without invoking callbacks, and recover
  poisoned shards after shared or mutable callback panics.
- Check atomic typed borrowing, reservation, panic recovery and slot reuse
  in Miri across multiple thread schedules.

## [0.4.0] - 2026-12-17

### Changed

- Replace the local hardware capability engine with Cap Potentia 0.1.0.
  Materia retains its memory-specific flags, cached native CPU detection
  and ordered kernel selection. Core remains dependency-free.
- Use the canonical provider trait with associated `Set`, typed missing
  capability diagnostics and named flag metadata.
- Replace `Capability::NONE` with `Capability::empty()` and `without`
  with `difference`; no legacy aliases are provided.
- Synchronize all four workspace packages to 0.4.0; retain Rust 1.100.0.

### Testing

- Extend public capability contract tests and dependency boundary checks.
- Extend CI with no-default-feature tests and documentation builds.
- Keep the existing memory ownership, cursor and pool algorithms unchanged.

## [0.3.0] - 2026-12-17

### Added

- Add `BufferChain::try_push` with typed byte-limit, segment-limit and
  descriptor reservation errors that preserve the input segment and source.
- Define a portable `PoolError` in `mem-materia-core`, including distinct
  errors for empty slots and zero-capacity pools.
- Expose `SlabPool::validate_nonempty` to distinguish invalid consumer
  configuration from temporary pool exhaustion.
- Cover nonempty validation and canonical dependency boundaries with tests.
- Add `AlignedPool::try_new` for canonical typed construction errors while
  retaining the existing constructor and checkout API.

### Fixed

- Keep chain insertion error diagnostics independent of the storage owner's
  `Debug` implementation and avoid formatting retained payloads.
- Reject unrepresentable slab bitmap and lazy pool descriptor layouts as
  `PoolError::InvalidLayout` before any allocation attempt.

### Changed

- Re-export the canonical core error from the native backend; retain the
  existing native import path. The new enum variants require downstream
  exhaustive matches to be updated.
- Synchronize all four workspace crates and dependency requirements to 0.3.0.

## [0.2.0] - 2026-12-15

### Changed

- Raise the minimum supported Rust version (MSRV) from 1.85 to 1.100.0
  across the workspace. Rust edition 2024 and Cargo resolver 3 are retained.
- Synchronize all four workspace crates and internal dependency requirements
  to 0.2.0.
- Update the CI MSRV jobs, installation examples, package READMEs and
  English/Russian architecture documentation to match the new toolchain.
- Rust 1.85 users should remain on the 0.1 release line.

### Fixed

- Use the standard integer lowest-bit isolation operation and typed slice
  chunks to satisfy Rust 1.100 Clippy without suppressing warnings.
- Keep the required explicit unsafe block in the compile-time BMI2 path;
  use the safe intrinsic call inside the runtime kernel annotated with
  `#[target_feature(enable = "bmi2")]`. Both capability checks are retained.

## [0.1.1] - 2026-12-15

### Added

- Dedicated package READMEs for all four crates with registry and API
  documentation badges, installation examples, and ownership contracts.
- Registry and docs.rs links in the English and Russian workspace READMEs.
- Full-feature docs.rs configuration for the facade and native backend.

### Changed

- Synchronize all workspace package versions and internal dependency
  requirements to 0.1.1.
- Document explicit feature selection, the two storage pool policies,
  and portable default builds. Link each crate to its own API reference.

No memory API or runtime implementation changes compared with 0.1.0.

## [0.1.0] - 2026-12-15

### Added

- Initial registry release of the core, platform, native backend and facade.
- Portable ownership-aware buffers, shared ranges, segmented chains and
  cursors with `no_std + alloc`.
- Initialized aligned storage provider contract and memory-specific CPU
  capability flags.
- Native aligned heap storage, bounded fixed-layout slab pools, borrowed,
  owned, batch and group reservations, and optional CPU dispatch.
- Optional lazy aligned pool with explicit idle reclamation.

[0.3.0]: https://github.com/F000NKKK/mem-materia/releases/tag/v.0.3.0
[0.2.0]: https://github.com/F000NKKK/mem-materia/releases/tag/v.0.2.0
[0.1.1]: https://github.com/F000NKKK/mem-materia/releases/tag/v.0.1.1
[0.1.0]: https://crates.io/crates/mem-materia/0.1.0
[0.4.0]: https://github.com/F000NKKK/mem-materia/releases/tag/v.0.4.0
[0.5.0]: https://github.com/F000NKKK/mem-materia/releases/tag/v.0.5.0
