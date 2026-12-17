<div align="center">

# 🧱 mem-materia-core

### Portable Byte Ownership and Segmented Buffers

[![crates.io](https://img.shields.io/crates/v/mem-materia-core.svg?cacheSeconds=86400)](https://crates.io/crates/mem-materia-core)
[![docs.rs](https://img.shields.io/docsrs/mem-materia-core?cacheSeconds=86400)](https://docs.rs/mem-materia-core)
[![Downloads](https://img.shields.io/crates/d/mem-materia-core.svg?cacheSeconds=86400)](https://crates.io/crates/mem-materia-core)
[![License: MPL 2.0](https://img.shields.io/badge/license-MPL--2.0-blue.svg)](https://github.com/F000NKKK/mem-materia/blob/master/LICENSE)
[![MSRV](https://img.shields.io/badge/MSRV-1.100-lightgrey.svg)](https://github.com/F000NKKK/mem-materia/blob/master/Cargo.toml)

[Overview](#-overview) • [Features](#-key-features) • [Installation](#-installation) • [Quick Start](#-quick-start) • [Documentation](#-documentation)

</div>

---

## 📖 Overview

Dependency-free memory primitives for Rust using `no_std + alloc`. This crate is independent of operating systems, networking and async runtimes. Applications may use the same types through the [`mem-materia`](https://crates.io/crates/mem-materia) facade.

## 🌟 Key Features

- `Buffer` and `SharedBuffer`: owned byte ranges and shared immutable storage.
- `Segment` and `BufferChain`: bounded segmented byte sequences with one inline segment.
  `BufferChain::try_push` distinguishes byte, segment and descriptor reservation
  failures and returns the original segment.
- `Cursor`: traversal of segmented data.
- `take_prefix` transfers complete segment owners and shares only the affected boundary segment; `discard_prefix` consumes bytes without creating a second owner.
- Borrowed chunk traversal is exact-size and double-ended.

The next release adds portable typed storage: `Slab` for reusable indices,
`GenerationalSlab` for checked `GenerationKey` values, and
`GenerationalPool` for fixed-capacity admission. A removed key cannot
access a later occupant of that slot. These are separate from the native
`SlabPool` for aligned byte buffers.

## 📦 Installation

Version 0.4.0 requires Rust 1.100.0 or newer (edition 2024).

```toml
[dependencies]
mem-materia-core = "0.4.0"
```

## 🎓 Quick Start

```rust
use mem_materia_core::{BufferChain, Segment};

let mut input = BufferChain::new(1024, 8);
input.push(Segment::new(b"headpayload".to_vec())).unwrap();
input.discard_prefix(4).unwrap();
assert_eq!(input.chunks().next(), Some(b"payload".as_slice()));
```

## 📜 Contract Notes

The core forbids unsafe code. It does not impose an allocator provider, reactor or executor. Moving and splitting ranges does not copy payload bytes; sharing a boundary can allocate ownership metadata.

## 📖 Documentation

- **API reference:** [docs.rs/mem-materia-core](https://docs.rs/mem-materia-core)
- **Architecture:** [ARCHITECTURE.md](https://github.com/F000NKKK/mem-materia/blob/master/ARCHITECTURE.md)
- **Changelog:** [CHANGELOG.md](https://github.com/F000NKKK/mem-materia/blob/master/CHANGELOG.md)
- **Project:** [Mem Materia](https://github.com/F000NKKK/mem-materia)

## 📄 License

Licensed under the [Mozilla Public License 2.0](https://github.com/F000NKKK/mem-materia/blob/master/LICENSE).
