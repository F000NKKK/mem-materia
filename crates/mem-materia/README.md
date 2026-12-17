<div align="center">

# 🧱 mem-materia

### Ownership-First Memory Primitives for Rust

[![crates.io](https://img.shields.io/crates/v/mem-materia.svg?cacheSeconds=86400)](https://crates.io/crates/mem-materia)
[![docs.rs](https://img.shields.io/docsrs/mem-materia?cacheSeconds=86400)](https://docs.rs/mem-materia)
[![Downloads](https://img.shields.io/crates/d/mem-materia.svg?cacheSeconds=86400)](https://crates.io/crates/mem-materia)
[![License: MPL 2.0](https://img.shields.io/badge/license-MPL--2.0-blue.svg)](https://github.com/F000NKKK/mem-materia/blob/master/LICENSE)
[![MSRV](https://img.shields.io/badge/MSRV-1.100-lightgrey.svg)](https://github.com/F000NKKK/mem-materia/blob/master/Cargo.toml)

[Overview](#-overview) • [Features](#-key-features) • [Installation](#-installation) • [Quick Start](#-quick-start) • [Documentation](#-documentation)

</div>

---

## 📖 Overview

Application-facing facade for Mem Materia. Reexports the portable core and platform contracts and exposes native storage only when requested. No networking or async runtime dependency. Platform hardware contracts use Cap Potentia; the core remains dependency-free.

## 🌟 Key Features

- Ownership-oriented buffers, byte ranges, bounded chains and cursors.
- Portable `no_std + alloc` default build.
- `native`: global heap and bounded `SlabPool` with owned, borrowed and grouped leases.
- `runtime-dispatch`: optional native CPU capability selection; implies `native`.
- `aligned-pool`: optional lazy aligned storage with idle reclamation; implies `native`.
- `sharded-pool` (unreleased): fixed-capacity typed storage, independent of `aligned-pool`; implies `native` and uses `std`.

The next release adds portable typed storage: `Slab` for reusable indices,
`GenerationalSlab` for checked `GenerationKey` values, and
`GenerationalPool` for fixed-capacity admission. A removed key cannot
access a later occupant of that slot. These are separate from the native
`SlabPool` for aligned byte buffers.

For the new pools, the facade keeps portable types at the crate root.
With `native`, `mem_materia::native::AtomicGenerationalPool` stores
`NonZeroU32` payloads on targets with 64-bit atomics. With the unreleased `sharded-pool` feature,
`mem_materia::native::ShardedGenerationalPool<T>` offers typed storage
with independent shard locks. Its nonblocking operations may fail under
contention without consuming the caller's value or key.

## 📦 Installation

Version 0.4.0 requires Rust 1.100.0 or newer (edition 2024).

```toml
[dependencies]
mem-materia = "0.4.0"
# Optional storage policies:
# mem-materia = { version = "0.4.0", features = ["native"] }
# mem-materia = { version = "0.4.0", features = ["runtime-dispatch", "aligned-pool"] }
```

## 🎓 Quick Start

```rust
use mem_materia::{BufferChain, Segment};

let mut input = BufferChain::new(1024, 8);
input.push(Segment::new(b"firstsecond".to_vec())).unwrap();
let first = input.take_prefix(5).unwrap();
assert_eq!(first.chunks().next(), Some(b"first".as_slice()));
assert_eq!(input.chunks().next(), Some(b"second".as_slice()));
```

## 📜 Contract Notes

Use the default facade for portable ownership. Opt in to native storage for alignment and bounded allocation; choose a slab for fixed preallocated capacity or an aligned pool for individually reclaimable idle blocks. No fallback between pools is implicit.

## 📖 Documentation

- **API reference:** [docs.rs/mem-materia](https://docs.rs/mem-materia)
- **Architecture:** [ARCHITECTURE.md](https://github.com/F000NKKK/mem-materia/blob/master/ARCHITECTURE.md)
- **Changelog:** [CHANGELOG.md](https://github.com/F000NKKK/mem-materia/blob/master/CHANGELOG.md)
- **Project:** [Mem Materia](https://github.com/F000NKKK/mem-materia)

## 📄 License

Licensed under the [Mozilla Public License 2.0](https://github.com/F000NKKK/mem-materia/blob/master/LICENSE).
