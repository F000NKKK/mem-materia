<div align="center">

<a id="top"></a>

# 🧱 Mem Materia

### Ownership-first memory primitives for Rust

[![crates.io](https://img.shields.io/crates/v/mem-materia.svg?cacheSeconds=86400)](https://crates.io/crates/mem-materia)
[![docs.rs](https://img.shields.io/docsrs/mem-materia?cacheSeconds=86400)](https://docs.rs/mem-materia)
[![Downloads](https://img.shields.io/crates/d/mem-materia.svg?cacheSeconds=86400)](https://crates.io/crates/mem-materia)
[![CI](https://github.com/F000NKKK/mem-materia/actions/workflows/ci.yml/badge.svg)](https://github.com/F000NKKK/mem-materia/actions/workflows/ci.yml)
[![License: MPL 2.0](https://img.shields.io/badge/license-MPL--2.0-blue.svg)](LICENSE)
[![Rust](https://img.shields.io/badge/Rust-2024-orange.svg)](Cargo.toml)

[![MSRV](https://img.shields.io/badge/MSRV-1.100-lightgrey.svg)](Cargo.toml)

🇺🇸 **English** | 🇷🇺 [Русский](README.ru.md)

[Installation](#-installation) • [Changelog](CHANGELOG.md) • [Architecture](ARCHITECTURE.md) • [Source](crates/) • [Development](#-development)

</div>

---

## 📖 Overview

Ownership-oriented memory primitives for Rust. Independent of operating systems,
networking protocols and async runtimes.

The portable core uses `no_std + alloc`. Contiguous buffers move their owner
without copying bytes. Segment chains keep one segment inline; a partial
boundary split promotes only the affected segment to shared ownership.
`BufferChain::try_push` reports typed limit and descriptor reservation errors
without losing the rejected segment.

| Crate | Responsibility |
| --- | --- |
| mem-materia-core | Buffer ranges, ownership, segmented sequences and cursors |
| mem-materia-platform | Initialized aligned storage and Cap Potentia capability contracts |
| mem-materia-backend-native | Aligned storage, bounded slab pools and optional CPU dispatch |
| mem-materia | Facade; native heap is opt-in |

The optional `native` backend includes `SlabPool`, a fixed-layout aligned slab pool.
Owned leases can cross threads and shared buffer views; borrowed leases,
batches and groups avoid per-checkout reference counting. Exhaustion is
explicit, with no fallback allocation. The `runtime-dispatch` feature
selects a supported batch bitmap kernel when the pool is constructed.
The opt-in `aligned-pool` feature instead exposes `AlignedPool`: lazy,
individually allocated storage with explicit idle reclamation and a slot
limit. It uses `std` synchronization and returns `Ok(None)` at capacity.
Use `AlignedPool::try_new` for typed construction errors (`PoolError`).
Both pools preserve owner identity; neither implicitly falls back to the other.
OS page mappings and downstream I/O integration remain separate work.

```rust
use mem_materia::{BufferChain, Segment};

let mut input = BufferChain::new(1024, 8);
input.push(Segment::new(b"firstsecond".to_vec())).unwrap();
let first = input.take_prefix(5).unwrap();
assert_eq!(first.chunks().next(), Some(b"first".as_slice()));
assert_eq!(input.chunks().next(), Some(b"second".as_slice()));
```

Use `input.discard_prefix(n)` when consumed bytes are no longer needed.
Unlike `take_prefix`, it does not create a second owner for a partial segment.

The `sharded-pool` feature selects `native::ShardedGenerationalPool<T>`
for typed slots shared across threads. It uses `std` and is independent of
`aligned-pool`. `with` and `with_mut` provide scoped shared/exclusive borrows;
`try_with` and `try_with_mut` report shard contention without waiting. The
callback borrow cannot escape the lock, and callbacks must not re-enter
blocking pool operations. A single owner can use the portable
`GenerationalSlab<T>` without any feature.

### Atomic typed slots

Enable `native`. `AtomicTypedPool<T>` offers nonblocking shared leases, scoped mutable
borrows and removal reservations on targets with 64-bit atomics.
Shared cross-thread access requires `T: Send + Sync`; contention is
`Err(SlotBusy)`, not a stale-key result. For owned `NonZeroU32` values
without borrowing, choose the separate packed `AtomicGenerationalPool`.

```rust
use mem_materia::native::{AtomicTypedPool, SlotBusy};

let pool = AtomicTypedPool::try_new(1).unwrap();
let key = pool.try_insert_from(0, String::from("job")).unwrap();
let lease = pool.try_read(key).unwrap().unwrap();
assert_eq!(lease.as_str(), "job");
assert_eq!(pool.try_remove(key), Err(SlotBusy));
drop(lease);
assert_eq!(pool.try_with_mut(key, |job| job.push('!')), Ok(Some(())));
assert_eq!(pool.try_remove(key).unwrap().as_deref(), Some("job!"));
```

## Hardware capabilities

The platform crate uses [Cap Potentia 0.1.0](https://crates.io/crates/cap-potentia) for typed CPU capability sets and provider contracts. The core remains dependency-free. Native detection is cached; kernel selection occurs at pool construction, not on each checkout. Linux, Windows and macOS use the same portable contracts.

Portable typed storage includes: `Slab` for reusable indices,
`GenerationalSlab` for checked `GenerationKey` values, and
`GenerationalPool` for fixed-capacity admission. A removed key cannot
access a later occupant of that slot. These are separate from the native
`SlabPool` for aligned byte buffers.

## 📦 Installation

The `0.5.0` release line requires Rust **1.100.0** or newer and uses the
Rust 2024 edition (Cargo resolver 3). All four workspace crates share the
same version and MSRV. The 0.1 line retains its Rust 1.85 minimum.
See the [changelog](CHANGELOG.md) for release status and changes.

```toml
[dependencies]
mem-materia = "0.5.0"
# Optional fixed-layout slab storage:
# mem-materia = { version = "0.5.0", features = ["native"] }
# Optional runtime CPU dispatch and lazy aligned pool:
# mem-materia = { version = "0.5.0", features = ["runtime-dispatch", "aligned-pool"] }
```

| Package | Registry | API reference |
| --- | --- | --- |
| [mem-materia-core](crates/mem-materia-core/README.md) | [crates.io](https://crates.io/crates/mem-materia-core) | [docs.rs](https://docs.rs/mem-materia-core) |
| [mem-materia-platform](crates/mem-materia-platform/README.md) | [crates.io](https://crates.io/crates/mem-materia-platform) | [docs.rs](https://docs.rs/mem-materia-platform) |
| [mem-materia-backend-native](crates/mem-materia-backend-native/README.md) | [crates.io](https://crates.io/crates/mem-materia-backend-native) | [docs.rs](https://docs.rs/mem-materia-backend-native) |
| [mem-materia](crates/mem-materia/README.md) | [crates.io](https://crates.io/crates/mem-materia) | [docs.rs](https://docs.rs/mem-materia) |

## 🧩 Architecture

```text
Facade (mem-materia)
  ├─ Core: ranges, ownership, chains and cursors
  ├─ Platform: storage and hardware contracts → Cap Potentia
  └─ Native backend (optional) → Core + Platform
```

See [ARCHITECTURE.md](ARCHITECTURE.md) for invariants and performance gates.

## 🛠️ Development

```sh
rustup toolchain install 1.100.0
python3 scripts/check_architecture.py --self-test
python3 scripts/check_architecture.py
cargo check --workspace
cargo +1.100.0 test --workspace --all-features
```

See the architecture and repository CI for the supported feature matrix.

### Workspace releases

The 0.5.0 metadata and changelog are prepared. Preview with `python3 scripts/release.py --publish --dry-run` or publish with `python3 scripts/release.py --publish` after CI passes; do not bump again.
Keep release notes under `## [Unreleased]` in `CHANGELOG.md` before bumping.
Without `--publish` the script prepares the files locally for review. With
`--publish` it requires Cargo registry credentials and authenticated `gh`,
checks the workspace, commits the bump, publishes crates in dependency order
and verifies the registry archives before creating one tag and GitHub release.
If interrupted, resume from the same commit with `python3 scripts/release.py --publish`.
For a version that was already bumped manually, use `--finalize` to date
its existing changelog entry without bumping it again.
