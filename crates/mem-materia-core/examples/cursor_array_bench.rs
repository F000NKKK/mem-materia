//! Fixed-width fields: cargo run --release -p mem-materia-core --example cursor_array_bench

use mem_materia_core::{BufferChain, Segment};
use std::hint::black_box;
use std::time::Instant;

const ITERATIONS: u32 = 131_072;
const DATA: [u8; 64] = [42; 64];

fn main() {
    println!("bytes,segments,mode,median_ns_per_field");
    compare::<16>(1);
    compare::<16>(4);
    compare::<64>(1);
    compare::<64>(4);
    compare::<64>(16);
}

fn compare<const N: usize>(segments: usize) {
    let mut buffer = BufferChain::new(N, segments);
    for chunk in DATA[..N].chunks_exact(N / segments) {
        buffer.push(Segment::new(chunk)).unwrap();
    }
    let bytewise = || {
        let start = Instant::now();
        for _ in 0..ITERATIONS {
            let mut cursor = black_box(&buffer).cursor();
            let result: [u8; N] = core::array::from_fn(|_| cursor.read_u8().unwrap());
            black_box(result);
            black_box(cursor);
        }
        start.elapsed().as_secs_f64() * 1e9 / f64::from(ITERATIONS)
    };
    let chunkwise = || {
        let start = Instant::now();
        for _ in 0..ITERATIONS {
            let mut cursor = black_box(&buffer).cursor();
            black_box(cursor.read_array::<N>().unwrap());
            black_box(cursor);
        }
        start.elapsed().as_secs_f64() * 1e9 / f64::from(ITERATIONS)
    };
    for _ in 0..2 {
        black_box(bytewise());
        black_box(chunkwise());
    }
    let mut a = [0.0; 7];
    let mut b = [0.0; 7];
    for i in 0..7 {
        if i % 2 == 0 {
            a[i] = bytewise();
            b[i] = chunkwise();
        } else {
            b[i] = chunkwise();
            a[i] = bytewise();
        }
    }
    a.sort_unstable_by(f64::total_cmp);
    b.sort_unstable_by(f64::total_cmp);
    println!("{N},{segments},bytewise,{:.3}", a[3]);
    println!("{N},{segments},chunkwise,{:.3}", b[3]);
}
