# Architecture

[Русский](ARCHITECTURE.ru.md) · [Shared rules](RULES.md)

## Dependency direction

- Core: no_std + alloc, safe Rust, no runtime or platform dependency.
- Platform: no_std contracts for initialized byte storage with explicit layout.
- Backends: implement platform contracts; unsafe code stays at the allocation boundary.
- Facade: re-export the same types, never duplicate them.

## Ownership and performance invariants

1. Moving a contiguous buffer transfers its original owner. Range changes are
   metadata only. No implicit copying, allocation or atomic reference counting.
2. A segment is exclusive by default. Splitting a segment internally creates
   shared ownership of the original storage; whole-segment moves do not.
3. An empty chain and a single-segment chain allocate no descriptor collection.
   Additional segments use a deque. Limits bound both visible bytes and segment
   count, not the physical size of retained backing allocations.
4. A cursor borrows contiguous chunks and walks logical message boundaries.
   Skips read range metadata only; advancing to the end does not traverse the chain.
   A scalar read borrows each segment it touches once, including a split word.
   Fixed-width fields can be read into a stack array without flattening or allocating.
   Variable-width reads reuse the caller’s slice and leave it untouched on short input.
   It never flattens the sequence. Small scalar reads are value copies.
5. The native heap backend guarantees requested alignment and initialized bytes.
   Future receive-specific uninitialized storage must expose only committed bytes.
6. Pool credits and storage leases must survive all shared views and pending
   I/O. A pool belongs to the allocation layer; no protocol-specific pool is
   needed for unchanged data. External lease types can be used as buffer owners.

`BufferChain::discard_prefix` releases fully consumed segments and narrows
an interior suffix in place. Unlike `take_prefix`, it does not create a
second owner or a descriptor collection. Existing shared owners stay shared;
exclusive owners stay exclusive. Invalid counts leave the chain unchanged.
Borrowed chunk traversal preserves logical order and never consumes owners.

## Integration roadmap

The opt-in `aligned-pool` heap backend leases initialized fixed-layout storage
and caps checked-out, idle and in-progress payload allocations. Credits remain
charged through all shared views; the last owner may return storage from a
different thread. Explicit reclamation frees idle buffers, and checked-out
leases do not keep the pool alive. Pool metadata is reserved up front; payload
allocation is lazy, and no allocation is performed when releasing a lease.

Add OS mapping backends only when
real platform capabilities are implemented. Introduce bounded receive and
scatter/gather contracts in Async Lattice, then connect Transport, Tunnel,
Link, IP, TLS, QUIC, HTTP and DNS. Keep protocol and runtime dependencies out
of Materia.

Performance gates: measure allocations, bytes copied, latency, throughput
and memory retained by shared views. Verify pointer identity and exactly-once
release. Avoid claiming zero-copy across encryption or kernel boundaries
without measurements and provider guarantees.

## Executable dependency boundaries

The four-crate graph is checked by [scripts/check_architecture.py](scripts/check_architecture.py)
using Cargo metadata without resolving external dependencies. Core and Platform
have no dependencies. The native backend depends only on Platform; the facade
uses Core and Platform and activates the native backend only through the explicit
`native` feature. Default features are empty. All declared edges must refer to
the correct workspace packages; new crates, external dependencies (including
test/build dependencies), target-specific edges and changed feature contracts
require explicit review. This is a declaration check, not an unsafe-code audit
or a proof of runtime memory behavior.

The independent architecture CI job uses Rust 1.85, the workspace MSRV.
Run locally with Python 3 and Cargo:

```sh
python3 scripts/check_architecture.py --self-test
python3 scripts/check_architecture.py
```

## Canonical buffer compatibility surface

`BufferChain::chunks` now exposes exact remaining length, double-ended
traversal and fused exhaustion. Its iterator borrows the inline head and
existing deque, without copying payloads or transferring storage ownership.
Zero-length prefix transfer leaves even an empty reserved queue unchanged.

The shared-buffer constructors `new` and `from_owned`, recovery method
`try_into_owned`, and chain aliases `split_to` and `pop_front` reuse the
existing implementation. They support migration of Async's legacy names
without conversion wrappers or duplicate ownership algorithms. The
`async_compat` integration test exercises local re-exports of canonical
Materia types; it does not compile Async or its downstream consumers.

## Domain-local capability providers

Platform declares memory/bitmap Capability and CapabilityProvider. Native hardware::NativeCapabilities exposes a cached usable CPU/OS snapshot with the explicit runtime-dispatch feature. Default builds remain no_std. Miri reports no optional hardware. Async maps the needed subset in its backend, without re-detecting inherited CPU flags. SDK composes providers. Core is unchanged; no additional library or reverse edge.
