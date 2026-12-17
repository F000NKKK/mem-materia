<div align="center">

# ⚙️ mem-materia-backend-native

### Aligned Allocations, Bounded Slab Pools and CPU Dispatch

[![crates.io](https://img.shields.io/crates/v/mem-materia-backend-native.svg?cacheSeconds=86400)](https://crates.io/crates/mem-materia-backend-native)
[![docs.rs](https://img.shields.io/docsrs/mem-materia-backend-native?cacheSeconds=86400)](https://docs.rs/mem-materia-backend-native)
[![Downloads](https://img.shields.io/crates/d/mem-materia-backend-native.svg?cacheSeconds=86400)](https://crates.io/crates/mem-materia-backend-native)
[![License: MPL 2.0](https://img.shields.io/badge/license-MPL--2.0-blue.svg)](https://github.com/F000NKKK/mem-materia/blob/master/LICENSE)
[![MSRV](https://img.shields.io/badge/MSRV-1.100-lightgrey.svg)](https://github.com/F000NKKK/mem-materia/blob/master/Cargo.toml)

[Overview](#-overview) • [Features](#-key-features) • [Installation](#-installation) • [Quick Start](#-quick-start) • [Documentation](#-documentation)

</div>

---

## 📖 Overview

Native storage implementation backed by Rust's global allocator. Provides explicitly selected storage policies without a runtime or an implicit fallback allocator. The default build uses `no_std + alloc`.

## 🌟 Key Features

- `GlobalHeap` / `AlignedStorage`: individually owned zero-initialized aligned allocations.
- `SlabPool`: fixed-layout bounded slab with exclusive owned or borrowed leases, locality-aware acquisition, and batch/group reservations.
- `runtime-dispatch`: optional hardware capability detection and batch bitmap kernel selection.
- `aligned-pool`: optional lazy `AlignedPool` with a slot limit and explicit idle reclamation; `try_new` distinguishes invalid layouts from allocation failure.

## 📦 Installation

Version 0.4.0 requires Rust 1.100.0 or newer (edition 2024).

```toml
[dependencies]
mem-materia-backend-native = "0.4.0"
# Optional features:
# mem-materia-backend-native = { version = "0.4.0", features = ["runtime-dispatch", "aligned-pool"] }
```

## 🎓 Quick Start

```rust
use core::alloc::Layout;
use mem_materia_backend_native::SlabPool;

let pool = SlabPool::new(Layout::from_size_align(256, 64).unwrap(), 8).unwrap();
let mut lease = pool.try_acquire().unwrap();
lease.as_mut()[0] = 42;
assert_eq!(lease.as_ref()[0], 42);
drop(lease);
```

With `runtime-dispatch` enabled, `hardware::NativeCapabilities` implements the canonical Cap Potentia provider contract. The cached CPU snapshot is shared across pools; callers may disable capabilities but cannot enable unsupported instructions.

## 📜 Contract Notes

Slab capacity is reserved at construction; exhaustion returns a typed error instead of allocating fallback storage. Borrowed leases remain tied to their pool; owned leases can outlive a pool handle. The separate lazy aligned pool returns `Ok(None)` when all slots are in use. Both optional features require `std`. Neither policy maps OS pages.

## 📖 Documentation

- **API reference:** [docs.rs/mem-materia-backend-native](https://docs.rs/mem-materia-backend-native)
- **Architecture:** [ARCHITECTURE.md](https://github.com/F000NKKK/mem-materia/blob/master/ARCHITECTURE.md)
- **Changelog:** [CHANGELOG.md](https://github.com/F000NKKK/mem-materia/blob/master/CHANGELOG.md)
- **Project:** [Mem Materia](https://github.com/F000NKKK/mem-materia)

## 📄 License

Licensed under the [Mozilla Public License 2.0](https://github.com/F000NKKK/mem-materia/blob/master/LICENSE).
