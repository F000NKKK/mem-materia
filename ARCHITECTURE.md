# Architecture

[Русский](ARCHITECTURE.ru.md) · [Shared rules](RULES.md)

## Dependency direction

The workspace targets Rust 1.100.0 (MSRV), edition 2024 and Cargo resolver 3.

- Core: no_std + alloc, safe Rust, no runtime or platform dependency.
- Platform: no_std contracts for initialized byte storage with explicit layout.
- Backends: implement platform contracts; unsafe code stays at the allocation and slot-storage boundaries.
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
`BufferChain::try_push` reports byte and segment limits separately and uses
fallible descriptor reservation, preserving the original segment and chain
on error. The compatibility `push` retains its existing allocation policy.

## Integration roadmap

The fixed-layout aligned pool, bounded capacity and cross-thread lease
reclamation are implemented below. Add OS mapping backends only when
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
using Cargo metadata without resolving external dependencies. Core has no dependencies. Platform depends only on Cap Potentia. The native backend depends on Platform and Core (which owns `PoolError`); the facade
uses Core and Platform and activates the native backend through the explicit
`native` feature (also selected by `runtime-dispatch`, `aligned-pool`, and `sharded-pool`). Default features are empty. Internal edges must refer to the correct workspace packages; Cap Potentia is the sole reviewed external dependency. New crates, external dependencies (including
test/build dependencies), target-specific edges and changed feature contracts
require explicit review. This is a declaration check, not an unsafe-code audit
or a proof of runtime memory behavior.

The independent architecture CI job uses Rust 1.100.0, the workspace MSRV.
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

## Fixed-layout aligned slab pool

SlabPool owns one slab with an alignment-padded stride, and a word-sized
atomic occupancy bitmap. A successful acquire CAS reserves one disjoint
slot; release clears its bit with Release after the last lease owner is
destroyed. Each checkout zeroes exactly the requested visible bytes before
exposing them. Leases keep the slab alive through Arc, including across
threads and shared buffer views. No fallback allocation occurs on exhaustion.
The pool retains its complete slab until its last owner disappears; this is
not a secure erasure facility. StorageProvider accepts exactly the configured
layout. Zero-size and zero-capacity layouts are explicitly supported.
A try-acquire scans the bitmap once; under competition it may miss a slot
released after it has passed that word. No fairness or wait guarantee.

## Individually reclaimable aligned pool

The opt-in `aligned-pool` feature retains `AlignedPool::new(Layout, NonZeroUsize)`
and `try_acquire() -> Result<Option<AlignedLease>, AllocationError>`.
New callers can use `AlignedPool::try_new` with the canonical `PoolError` to
separate unrepresentable payload or descriptor layouts from allocation failure.
Payload allocations are lazy, slot credits include allocations and releases
in progress, and idle blocks can be released with `reclaim_idle`.
Outstanding leases remain valid after pool destruction. This std-based
backend policy differs from `SlabPool`, which reserves one slab eagerly,
returns `PoolError::Exhausted`, and retains it until its final owner drops.
The two policies share canonical buffer owners and the existing native
backend; no implicit selection, duplicate core types or new crate is needed.
Existing `AlignedPool` callers retain their contract. Slab users explicitly
choose `SlabPool` for fixed-size reusable byte storage.

## Locality hints for concurrent pool acquisition

The optional try_acquire_near method starts at a caller-selected bitmap
word and wraps through all other words. It neither partitions nor reserves
capacity. Each bitmap word is aligned to 64 bytes to reduce false sharing
on machines with matching cache lines. Padding bits in the last word are
permanently occupied; they cannot be claimed. Metadata costs 64 bytes per
word instead of one machine word, so measure both latency and retained
memory. Ordinary acquisition still starts at the first word.

## Borrowed pool leases

Short-lived consumers may borrow a slot using try_borrow or try_borrow_near.
The lease borrows the pool handle, so no Arc increment/decrement is needed
on checkout or drop. The same occupancy bits govern both lease kinds.
into_owned transfers the slot without release or zeroing, cloning the Arc
once. The borrow lifetime bounds use in shared BufferChain views and scoped
threads. StorageProvider continues to return independently owned PoolLease.

## Batch slot reservation

BorrowedBatch reserves a nonempty subset of one bitmap word with a single
successful acquire CAS. A request is an upper bound, not an exact count;
zero limit yields an empty iterator. Each next transfers one reserved bit
into an independent BorrowedPoolLease and initializes its visible bytes.
Unconsumed reservations are released with one release RMW on drop. Yielded
leases can outlive the iterator and return their bits independently, or
transfer ownership to PoolLease. No temporary allocation or payload copy.
The iterator may reserve capacity that it has not yet exposed to callers.

## Group-owned slab reservations

BorrowedGroup owns a single reserved word mask and exposes initialized
chunks borrowed from the group. The mutable iterator consumes each bit
once and never forms a whole-slab slice. Multiple nonempty returned chunks
are disjoint. No chunk can outlive the group. Dropping it returns the entire
mask with a single Release RMW. A partially consumed BorrowedBatch can
transfer its remaining mask into a group; yielded leases are unaffected.
This path is intended for buffers with a common reclamation lifetime.

## Bulk initialization of group-owned slots

A reserved bitmap mask is decomposed into contiguous runs of set bits.
For each run, one write_bytes clears the span from the first slot to the
end of the last slot, including alignment padding between reserved slots.
Unselected slots and trailing padding are never touched. Zero-sized slots
perform no writes. The operation retains exclusive ownership of the entire
run and uses the compiler's portable memset lowering; no instruction-set
extension is required. No runtime feature or dependency change.

The hybrid zeroing path detects masks with no adjacent set bits and clears
those slots individually. Dense and mixed masks retain contiguous-run
coalescing. Explicit x86 vector kernels are diagnostic examples only.

## Batch bit selection

Dense free runs use a bounded mask shift; sparse masks retain the portable
bit-clearing loop. x86-64 builds explicitly compiled with target-feature
+bmi2 use PDEP to select the same lowest available bits. Default builds
remain portable and no runtime feature check is performed in the CAS loop.
Miri always exercises the portable implementation. Explicit target-feature
builds require a CPU supporting those features. Optional runtime selection
is described below.

The rank-selection candidate isolates the lowest bit directly for a
single-slot request. For near-full sparse selections, it removes a small
number of highest available bits instead of walking the requested prefix.
The BMI2 path remains unchanged. Both paths are checked against the same
reference model and measured independently from group initialization.

## Domain-local hardware capabilities

Portable platform::hardware contains only feature flags and ordered,
allocation-free selection of typed implementations. It is not a detector
and synthetic feature sets are not proof that unsafe instructions can run.
The native backend uses Rust's standard CPU/OS detection and caches the
snapshot in OnceLock. Miri uses the empty snapshot. The opt-in
runtime-dispatch feature keeps the default no_std contract and the Rust 1.100.0
MSRV; enabling it explicitly links std. Cap Potentia supplies the portable capability engine; no new workspace members are added. Native kernels keep their own target_feature annotations and
unsafe boundaries; the platform never calls an unsafe kernel. Pool creation
selects a function pointer once; acquisition does not probe CPUID. The
first integrated candidate is BMI2 PDEP. SIMD zeroing remains portable.
Hardware availability is distinct from performance policy: a backend may
remove a candidate or order candidates differently for measured workloads.
CPU detection follows the standard library's process-level CPU feature
contract, not per-core migration tracking. Explicit target-feature builds
still require the features they were compiled for.

Each domain owns its capability flags; the provider trait and set operations come from Cap Potentia.
Materia publishes native::hardware::NativeCapabilities and its cached
snapshot. Async's native backend maps the reported CPU capabilities to
its local flags and probes only additional runtime-specific capabilities.
No reverse dependency. This follows the Net Lattice
capability pattern; shared architecture does not imply shared type identity.

Only memory and bitmap-kernel capabilities are modeled here. AES, CRC and
other unrelated protocol instructions are intentionally absent. Flag values
are domain-local; consumers map by named capability, not integer casts.

The runtime-dispatch pool constructor accepts a disabled capability mask.
It only subtracts from the trusted process snapshot; it never enables a
kernel from caller-provided flags. batch_capability reports the separately
selected kernel, not all available CPU instructions. The policy is fixed
for the pool lifetime, including all cloned handles. An explicitly compiled
target-feature remains a binary-wide CPU requirement. A forced portable
kernel is useful for same-binary comparison and conservative policy.

## Memory stabilization

The 0.4 release integrates the pool and hardware provider without
replacing existing Core buffer, chain or cursor algorithms. Portable and
runtime-dispatch profiles remain explicit. Compare group reclamation,
locality hints, same-binary dispatch and heap allocation separately; an
individual tiny allocation can be faster on the global heap. The slab is
bounded by configured capacity and retained until the final owner drops.

## Atomic typed ownership

`AtomicTypedPool<T>` is native storage for targets with 64-bit atomics,
not a new core dependency. Each preallocated slot publishes its generation,
writer/reservation flags and reader count through one atomic state word.
The value is accessed only after a successful reader-count or exclusive
transition; releasing a lease or scoped mutation publishes before reuse.
A removal reservation rejects new shared leases but preserves existing ones.
Dropping the reservation reopens the slot; sustained contention does not
guarantee admission. Slots retire rather than wrapping a generation.
