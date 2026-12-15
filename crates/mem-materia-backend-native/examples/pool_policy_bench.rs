//! Compare detected and restricted dispatch in one portable binary.
#[cfg(feature = "runtime-dispatch")]
mod bench {
    use std::{alloc::Layout, hint::black_box, time::Instant};

    use mem_materia_backend_native::{
        AlignedPool,
        hardware::{Capability, features},
    };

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

    pub fn run() {
        let bits = usize::BITS as usize;
        eprintln!("detected: {:?}", features());
        println!("case,bytes,limit,selected,portable_ns,auto_ns,speedup");
        for size in [0, 64, 512] {
            let layout = Layout::from_size_align(size, 64).unwrap();
            let portable = AlignedPool::new_with_disabled(layout, bits, Capability::BMI2).unwrap();
            let auto = AlignedPool::new(layout, bits).unwrap();
            assert_eq!(portable.batch_capability(), Capability::NONE);
            eprintln!("selected: {:?}", auto.batch_capability());
            for (case, available) in [
                ("dense", usize::MAX),
                ("alternating", usize::MAX / 3),
                ("mixed", (usize::MAX / 5) | (1 << (bits - 1))),
            ] {
                let pools = [&portable, &auto];
                let guards = pools.map(|pool| {
                    let all: Vec<_> = (0..bits).map(|_| pool.try_borrow().unwrap()).collect();
                    all.into_iter()
                        .enumerate()
                        .filter_map(|(i, lease)| (available & (1 << i) == 0).then_some(lease))
                        .collect::<Vec<_>>()
                });
                for limit in [1, 4, 8, 16, 24, 31, 32, 63, 64] {
                    let actual = (available.count_ones() as usize).min(limit);
                    let mut samples = [[0.0; 2]; 7];
                    for pool in pools {
                        measure(pool, limit, actual);
                    }
                    for (round, sample) in samples.iter_mut().enumerate() {
                        for i in 0..2 {
                            let variant = (round + i) % 2;
                            sample[variant] = measure(pools[variant], limit, actual);
                        }
                    }
                    let mut a = samples.map(|row| row[0]);
                    let mut b = samples.map(|row| row[1]);
                    a.sort_by(f64::total_cmp);
                    b.sort_by(f64::total_cmp);
                    println!(
                        "{case},{size},{limit},{actual},{:.3},{:.3},{:.3}",
                        a[3],
                        b[3],
                        a[3] / b[3]
                    );
                }
                drop(guards);
            }
        }
    }
}

#[cfg(feature = "runtime-dispatch")]
fn main() {
    bench::run();
}

#[cfg(not(feature = "runtime-dispatch"))]
fn main() {
    println!("Enable runtime-dispatch to compare native and portable policies.");
}
