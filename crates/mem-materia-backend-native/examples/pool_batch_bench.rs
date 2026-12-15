//! Compare individual and batched reservations with equal buffer ownership.
use mem_materia_backend_native::{AlignedPool, BorrowedPoolLease};
use std::{alloc::Layout, hint::black_box, time::Instant};

const COUNT: usize = 65_536;

fn run(pool: &AlignedPool, width: usize, batch: bool) -> f64 {
    // Reuse the same stack array in both variants; no descriptor allocation.
    let mut held: [Option<BorrowedPoolLease<'_>>; 64] = std::array::from_fn(|_| None);
    let start = Instant::now();
    for _ in 0..COUNT / width {
        if batch {
            let reservation = pool.try_borrow_batch(width).unwrap();
            assert_eq!(reservation.len(), width);
            for (slot, lease) in held.iter_mut().zip(reservation) {
                *slot = Some(lease);
            }
        } else {
            for slot in &mut held[..width] {
                *slot = Some(pool.try_borrow().unwrap());
            }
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
    start.elapsed().as_secs_f64() * 1e9 / COUNT as f64
}

fn main() {
    println!("bytes,width,single_ns,batch_ns,speedup");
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
