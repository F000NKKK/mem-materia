//! Reproducible cursor microbench: cargo run --release -p mem-materia-core --example cursor_bench

use mem_materia_core::{BufferChain, Segment};
use std::hint::black_box;
use std::time::Instant;

const ITERATIONS: u32 = 131_072;
const CHUNK: [u8; 64] = [42; 64];

fn main() {
    println!("case,segments,median_ns_per_cursor");
    for segments in [1, 16, 128] {
        let total = segments * CHUNK.len();
        let mut chain = BufferChain::new(total, segments);
        for _ in 0..segments {
            chain.push(Segment::new(CHUNK.as_slice())).unwrap();
        }
        for (case, distance) in [("first_byte", 1), ("last_byte", total - 1), ("end", total)] {
            let run = || {
                let start = Instant::now();
                for _ in 0..ITERATIONS {
                    let mut cursor = black_box(&chain).cursor();
                    cursor.advance(black_box(distance)).unwrap();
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
            println!("{case},{segments},{:.3}", timings[3]);
        }
    }
}
