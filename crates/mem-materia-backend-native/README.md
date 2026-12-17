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
- `sharded-pool`: preallocated typed slots with one mutex per shard, scoped shared/exclusive callback borrows (`with` / `with_mut`), and nonblocking access variants. Requires `std`, not `aligned-pool`.

## 📦 Installation

Version 0.5.0 requires Rust 1.100.0 or newer (edition 2024).

```toml
[dependencies]
mem-materia-backend-native = "0.5.0"
# Optional features:
# mem-materia-backend-native = { version = "0.5.0", features = ["runtime-dispatch", "aligned-pool"] }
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

### Atomic typed borrowing

`AtomicTypedPool<T>` offers nonblocking shared leases, scoped mutable
borrows and removal reservations on targets with 64-bit atomics.
Shared cross-thread access requires `T: Send + Sync`; contention is
`Err(SlotBusy)`, not a stale-key result. For owned `NonZeroU32` values
without borrowing, choose the separate packed `AtomicGenerationalPool`.

```rust
use mem_materia_backend_native::{AtomicTypedPool, SlotBusy};

let pool = AtomicTypedPool::try_new(1).unwrap();
let key = pool.try_insert_from(0, String::from("job")).unwrap();
let lease = pool.try_read(key).unwrap().unwrap();
assert_eq!(lease.as_str(), "job");
assert_eq!(pool.try_remove(key), Err(SlotBusy));
drop(lease);
assert_eq!(pool.try_with_mut(key, |job| job.push('!')), Ok(Some(())));
assert_eq!(pool.try_remove(key).unwrap().as_deref(), Some("job!"));
```

## 📜 Contract Notes

Slab capacity is reserved at construction; exhaustion returns a typed error instead of allocating fallback storage. Borrowed leases remain tied to their pool; owned leases can outlive a pool handle. The separate lazy aligned pool returns `Ok(None)` when all slots are in use. Both optional features require `std`. Neither policy maps OS pages.

## 📖 Documentation

- **API reference:** [docs.rs/mem-materia-backend-native](https://docs.rs/mem-materia-backend-native)
- **Architecture:** [ARCHITECTURE.md](https://github.com/F000NKKK/mem-materia/blob/master/ARCHITECTURE.md)
- **Changelog:** [CHANGELOG.md](https://github.com/F000NKKK/mem-materia/blob/master/CHANGELOG.md)
- **Project:** [Mem Materia](https://github.com/F000NKKK/mem-materia)

## 📄 License

Licensed under the [Mozilla Public License 2.0](https://github.com/F000NKKK/mem-materia/blob/master/LICENSE).

### Atomic slot bitmap benchmark (development)

On a target with 64-bit atomics:

```sh
cargo run --locked --release -p mem-materia-backend-native --example atomic_bitmap_bench -- 150000 6
```

The example reports CSV samples for one and four workers. Each worker churns
one index in its own 64-slot word, warming up before measurement. Partial
words hold only the measured slot; full words have 63 retained slots and
transition from full to nonfull on every removal. Reported `ns_per_pair`
is the inverse of aggregate throughput (the slowest worker's elapsed time
divided by all measured pairs), not per-request latency. Allocation,
prefilling, thread startup, and warmup are excluded. Compare revisions using
the same Rust toolchain, CPU affinity, and workload, alternating the order
of the binaries between paired runs.

### Sharded typed-slot throughput

```sh
cargo run --locked --release -p mem-materia-backend-native --features sharded-pool --example sharded_slots_bench -- 150000 6
```

The example reports one CSV row per sample. All cases share a 64-slot pool,
use an identical two-word value, and validate every insert/remove pair. It
runs one worker on one shard and four workers on one or four shards, then
compares round-robin routing against stable worker hints on four shards.
Pool allocation, warmup, and thread creation are outside the timed interval;
the output includes retries and aggregate pairs per second. It does not
measure allocation latency or compare interchangeable APIs against the packed
atomic pool.
