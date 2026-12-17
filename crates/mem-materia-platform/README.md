<div align="center">

# 🔌 mem-materia-platform

### Storage Providers and Memory Capability Contracts

[![crates.io](https://img.shields.io/crates/v/mem-materia-platform.svg?cacheSeconds=86400)](https://crates.io/crates/mem-materia-platform)
[![docs.rs](https://img.shields.io/docsrs/mem-materia-platform?cacheSeconds=86400)](https://docs.rs/mem-materia-platform)
[![Downloads](https://img.shields.io/crates/d/mem-materia-platform.svg?cacheSeconds=86400)](https://crates.io/crates/mem-materia-platform)
[![License: MPL 2.0](https://img.shields.io/badge/license-MPL--2.0-blue.svg)](https://github.com/F000NKKK/mem-materia/blob/master/LICENSE)
[![MSRV](https://img.shields.io/badge/MSRV-1.100-lightgrey.svg)](https://github.com/F000NKKK/mem-materia/blob/master/Cargo.toml)

[Overview](#-overview) • [Features](#-key-features) • [Installation](#-installation) • [Quick Start](#-quick-start) • [Documentation](#-documentation)

</div>

---

## 📖 Overview

Portable `no_std` contracts for initialized aligned storage and memory-relevant hardware capabilities. Capability sets and provider contracts use Cap Potentia 0.1.0. Backends implement the contracts; this crate does not detect hardware or allocate storage itself.

## 🌟 Key Features

- `StorageProvider`: allocates zero-initialized storage with the requested size and alignment.
- `Capability` and `CapabilityProvider`: domain-local CPU capability reporting (SSE2, AVX, AVX2, AVX-512, BMI1/2, POPCNT, NEON).
- `hardware::Candidate` and `hardware::select`: select an implementation using explicitly supplied flags and a fallback.

## 📦 Installation

Version 0.4.0 requires Rust 1.100.0 or newer (edition 2024).

```toml
[dependencies]
mem-materia-platform = "0.4.0"
```

## 🎓 Quick Start

```rust
use mem_materia_platform::{Capability, CapabilityProvider};

fn supports_bmi2(provider: &impl CapabilityProvider<Set = Capability>) -> bool {
    provider.supports(Capability::BMI2)
}
```

The provider trait is shared with [Cap Potentia](https://docs.rs/cap-potentia). Use `provider.require(Capability::BMI2)` for typed diagnostics, `Capability::empty()` for an empty set and `difference()` to remove flags.

## 📜 Contract Notes

A successful allocation exposes exactly the requested initialized byte range and retains its address until the owner is dropped. CPU flags describe capabilities supplied by a provider, not an operating-system reactor or an automatic dispatch guarantee.

## 📖 Documentation

- **API reference:** [docs.rs/mem-materia-platform](https://docs.rs/mem-materia-platform)
- **Architecture:** [ARCHITECTURE.md](https://github.com/F000NKKK/mem-materia/blob/master/ARCHITECTURE.md)
- **Changelog:** [CHANGELOG.md](https://github.com/F000NKKK/mem-materia/blob/master/CHANGELOG.md)
- **Project:** [Mem Materia](https://github.com/F000NKKK/mem-materia)

## 📄 License

Licensed under the [Mozilla Public License 2.0](https://github.com/F000NKKK/mem-materia/blob/master/LICENSE).
