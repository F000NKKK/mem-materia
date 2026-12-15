//! Compare grouped reclamation against independent batch lease drops.
use std::{alloc::Layout, hint::black_box, time::Instant};

use mem_materia_backend_native::{AlignedPool, BorrowedPoolLease};

const COUNT: usize = 65_536;

fn run(pool: &AlignedPool, width: usize, grouped: bool) -> f64 {
    let mut held: [Option<BorrowedPoolLease<'_>>; 64] = std::array::from_fn(|_| None);
    let start = Instant::now();
    for _ in 0..COUNT / width {
        if grouped {
            let mut group = pool.try_borrow_group(width).unwrap();
            assert_eq!(group.len(), width);
            for chunk in group.chunks_mut() {
                black_box(&*chunk);
                chunk[0] = 42;
            }
            black_box(&group);
            drop(group);
        } else {
            let batch = pool.try_borrow_batch(width).unwrap();
            assert_eq!(batch.len(), width);
            for (slot, lease) in held.iter_mut().zip(batch) {
                *slot = Some(lease);
            }
            for slot in &mut held[..width] {
                let lease = slot.as_mut().unwrap();
                black_box(lease.as_ref());
                lease.as_mut()[0] = 42;
            }
            black_box(&held[..width]);
            for slot in &mut held[..width] {
                drop(slot.take().unwrap());
            }
        }
    }
    start.elapsed().as_secs_f64() * 1e9 / COUNT as f64
}

fn main() {
    println!("bytes,width,batch_ns,group_ns,speedup");
    for bytes in [64, 512, 4096] {
        let pool = AlignedPool::new(
            Layout::from_size_align(bytes, 64).unwrap(),
            usize::BITS as usize,
        )
        .unwrap();
        for width in [1, 4, 8, 16, 32, 64] {
            if width > pool.capacity() {
                continue;
            }
            run(&pool, width, false);
            run(&pool, width, true);
            let mut times = [[0.0; 2]; 7];
            for (round, sample) in times.iter_mut().enumerate() {
                for offset in 0..2 {
                    let variant = (round + offset) % 2;
                    sample[variant] = run(&pool, width, variant == 1);
                }
            }
            let mut first = times.map(|row| row[0]);
            let mut second = times.map(|row| row[1]);
            first.sort_by(f64::total_cmp);
            second.sort_by(f64::total_cmp);
            let a = first[3];
            let b = second[3];
            println!("{bytes},{width},{a:.3},{b:.3},{:.3}", a / b);
        }
    }
}
