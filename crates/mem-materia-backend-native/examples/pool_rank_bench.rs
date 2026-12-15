//! End-to-end batch selection with fixed fragmented reservations.
use std::{alloc::Layout, hint::black_box, time::Instant};

use mem_materia_backend_native::AlignedPool;

const COUNT: usize = 65_536;

fn measure(pool: &AlignedPool, requested: usize, actual: usize) -> f64 {
    let start = Instant::now();
    for _ in 0..COUNT {
        let group = pool.try_borrow_group(black_box(requested)).unwrap();
        assert_eq!(group.len(), actual);
        for bytes in group.chunks() {
            black_box(bytes);
        }
        drop(black_box(group));
    }
    start.elapsed().as_secs_f64() * 1e9 / COUNT as f64
}

fn main() {
    println!("case,bytes,limit,selected,median_ns_per_group");
    let bits = usize::BITS as usize;
    for size in [0, 64, 512] {
        let pool = AlignedPool::new(Layout::from_size_align(size, 64).unwrap(), bits).unwrap();
        for (case, available) in [
            ("dense", usize::MAX),
            ("alternating", usize::MAX / 3),
            ("mixed", (usize::MAX / 5) | (1 << (bits - 1))),
        ] {
            let all: Vec<_> = (0..bits).map(|_| pool.try_borrow().unwrap()).collect();
            let guards: Vec<_> = all
                .into_iter()
                .enumerate()
                .filter_map(|(i, lease)| (available & (1 << i) == 0).then_some(lease))
                .collect();
            let free = available.count_ones() as usize;
            for limit in [1, 4, 8, 16, 24, 31, 32, 63, 64] {
                let actual = free.min(limit);
                measure(&pool, limit, actual);
                let mut samples = [0.0; 7];
                for sample in &mut samples {
                    *sample = measure(&pool, limit, actual);
                }
                samples.sort_by(f64::total_cmp);
                println!("{case},{size},{limit},{actual},{:.3}", samples[3]);
            }
            drop(guards);
        }
    }
}
