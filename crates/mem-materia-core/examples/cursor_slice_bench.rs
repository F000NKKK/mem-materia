//! Runtime-sized fields: cargo run --release -p mem-materia-core --example cursor_slice_bench

use mem_materia_core::{BufferChain, Segment};
use std::hint::black_box;
use std::time::Instant;

const ITERATIONS: u32 = 262_144;

fn main() {
    println!("bytes,segments,median_ns_per_field");
    for (bytes, segments) in [(16, 1), (64, 1), (64, 4), (64, 16), (512, 4), (4096, 16)] {
        measure(bytes, segments);
    }
}

fn measure(bytes: usize, segments: usize) {
    let source: Vec<u8> = (0..bytes).map(|i| (i % 251) as u8).collect();
    let mut buffer = BufferChain::new(bytes, segments);
    for chunk in source.chunks_exact(bytes / segments) {
        buffer.push(Segment::new(chunk)).unwrap();
    }
    let mut output = vec![0; bytes];
    let mut read = || {
        let start = Instant::now();
        for _ in 0..ITERATIONS {
            let mut cursor = black_box(&buffer).cursor();
            cursor.read_exact_into(black_box(&mut output)).unwrap();
            black_box(&output);
            black_box(cursor);
        }
        start.elapsed().as_secs_f64() * 1e9 / f64::from(ITERATIONS)
    };
    for _ in 0..2 {
        black_box(read());
    }
    let mut samples: [f64; 7] = core::array::from_fn(|_| read());
    assert_eq!(output, source);
    samples.sort_unstable_by(f64::total_cmp);
    println!("{bytes},{segments},{:.3}", samples[3]);
}
