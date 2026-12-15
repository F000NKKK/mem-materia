//! Compare grouped zeroing with contiguous and fragmented reservations.
use std::{alloc::Layout, hint::black_box, time::Instant};

use mem_materia_backend_native::AlignedPool;

const COUNT: usize = 65_536;

fn measure(pool: &AlignedPool, width: usize) -> f64 {
    let rounds = COUNT / width;
    let start = Instant::now();
    for _ in 0..rounds {
        let mut group = pool.try_borrow_group(width).unwrap();
        assert_eq!(group.len(), width);
        for chunk in group.chunks_mut() {
            black_box(&*chunk);
            chunk.fill(42);
        }
        black_box(&group);
    }
    start.elapsed().as_secs_f64() * 1e9 / (rounds * width) as f64
}

fn main() {
    println!("case,bytes,width,median_ns_per_op");
    for bytes in [17, 64, 129, 512, 4096] {
        let slots = usize::BITS as usize;
        let pool = AlignedPool::new(Layout::from_size_align(bytes, 64).unwrap(), slots).unwrap();
        for fragmented in [false, true] {
            let mut guards = Vec::new();
            if fragmented {
                // Hold every odd slot throughout the measurement. The
                // selected free bits are all isolated from one another.
                let mut all: Vec<_> = (0..slots).map(|_| pool.try_borrow().unwrap()).collect();
                for (i, lease) in all.drain(..).enumerate() {
                    if i % 2 == 1 {
                        guards.push(lease);
                    }
                }
            }
            let available = if fragmented { slots / 2 } else { slots };
            for width in [1, 8, 16, 32, 64] {
                if width > available {
                    continue;
                }
                measure(&pool, width);
                let mut samples = [0.0; 7];
                for sample in &mut samples {
                    *sample = measure(&pool, width);
                }
                samples.sort_by(f64::total_cmp);
                let case = if fragmented { "fragmented" } else { "dense" };
                println!("{case},{bytes},{width},{:.3}", samples[3]);
            }
            drop(guards);
        }
    }
}
