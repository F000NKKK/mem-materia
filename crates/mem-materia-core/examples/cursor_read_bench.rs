//! Scalar reads: cargo run --release -p mem-materia-core --example cursor_read_bench

use mem_materia_core::{BufferChain, Segment};
use std::hint::black_box;
use std::time::Instant;

const ITERATIONS: u32 = 262_144;
const BYTES: [u8; 64] = [42; 64];

fn main() {
    println!("case,median_ns_per_read");
    for (case, parts) in [
        ("contiguous", [&BYTES[..], &[]]),
        ("crossing", [&BYTES[..1], &BYTES[1..]]),
        ("crossing_end", [&BYTES[..1], &BYTES[1..2]]),
        ("exact_end", [&BYTES[..2], &[]]),
    ] {
        let mut chain = BufferChain::new(BYTES.len(), 2);
        for part in parts {
            chain.push(Segment::new(part)).unwrap();
        }
        let run = || {
            let start = Instant::now();
            for _ in 0..ITERATIONS {
                let mut cursor = black_box(&chain).cursor();
                black_box(cursor.read_u16_be().unwrap());
                black_box(cursor);
            }
            start.elapsed().as_secs_f64() * 1e9 / f64::from(ITERATIONS)
        };
        for _ in 0..2 {
            black_box(run());
        }
        let mut timings = [0.0; 7];
        timings.fill_with(run);
        timings.sort_unstable_by(f64::total_cmp);
        println!("{case},{:.3}", timings[3]);
    }
}
