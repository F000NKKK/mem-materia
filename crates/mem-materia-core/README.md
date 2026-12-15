# Mem Materia Core

Portable, dependency-free byte ownership and range operations for Rust.
The crate uses `no_std + alloc` and does not depend on an executor,
networking protocol or platform provider.

```rust
use mem_materia_core::{BufferChain, Segment};

let mut input = BufferChain::new(1024, 8);
input.push(Segment::new(b"headpayload".to_vec())).unwrap();
input.discard_prefix(4).unwrap();
assert_eq!(input.chunks().next(), Some(b"payload".as_slice()));
```

Whole segments transfer ownership without copying payload bytes. Interior
splits share only the affected storage owner. Borrowed chunk traversal has
an exact remaining count and supports both directions.

Licensed under MPL-2.0. See the repository for architecture and tests.
