//! Compare borrowed and owned slab leases with identical initialized storage.

use std::{alloc::Layout, hint::black_box, sync::Barrier, thread, time::Instant};

use mem_materia_backend_native::{AlignedPool, PoolError};

const COUNT: usize = 65_536;

fn acquire_loop<T: AsRef<[u8]> + AsMut<[u8]>>(
    worker: usize,
    mut acquire: impl FnMut() -> Result<T, PoolError>,
) -> usize {
    let mut retries = 0;
    for _ in 0..COUNT {
        let mut lease = loop {
            match acquire() {
                Ok(lease) => break lease,
                Err(PoolError::Exhausted) => {
                    retries += 1;
                    std::hint::spin_loop();
                }
                Err(error) => panic!("unexpected pool error: {error}"),
            }
        };
        black_box(lease.as_ref());
        lease.as_mut()[0] = worker as u8;
        drop(black_box(lease));
    }
    retries
}

fn run(pool: &AlignedPool, workers: usize, borrowed: bool) -> (f64, usize) {
    if workers == 1 {
        let start = Instant::now();
        let retries = if borrowed {
            acquire_loop(0, || pool.try_borrow())
        } else {
            acquire_loop(0, || pool.try_acquire())
        };
        return (start.elapsed().as_secs_f64() * 1e9 / COUNT as f64, retries);
    }
    let ready = Barrier::new(workers + 1);
    let start = Barrier::new(workers + 1);
    let finish = Barrier::new(workers + 1);
    thread::scope(|scope| {
        let mut handles = Vec::with_capacity(workers);
        for worker in 0..workers {
            let (ready, start, finish) = (&ready, &start, &finish);
            handles.push(scope.spawn(move || {
                let hint = worker * usize::BITS as usize;
                ready.wait();
                start.wait();
                let retries = if borrowed {
                    acquire_loop(worker, || pool.try_borrow_near(hint))
                } else {
                    acquire_loop(worker, || pool.try_acquire_near(hint))
                };
                finish.wait();
                retries
            }));
        }
        ready.wait();
        let time = Instant::now();
        start.wait();
        finish.wait();
        let elapsed = time.elapsed().as_secs_f64() * 1e9 / (COUNT * workers) as f64;
        let retries = handles
            .into_iter()
            .map(|handle| handle.join().unwrap())
            .sum();
        (elapsed, retries)
    })
}

fn main() {
    println!("bytes,workers,owned_ns,borrowed_ns,speedup,owned_retries,borrowed_retries");
    for workers in [1, 2, 4, 8] {
        for size in [64, 512, 4096] {
            let pool = AlignedPool::new(
                Layout::from_size_align(size, 64).unwrap(),
                workers * usize::BITS as usize,
            )
            .unwrap();
            let mut times = [[0.0; 2]; 7];
            let mut retries = [0; 2];
            for borrowed in [false, true] {
                run(&pool, workers, borrowed);
            }
            for (round, sample) in times.iter_mut().enumerate() {
                for offset in 0..2 {
                    let variant = (round + offset) % 2;
                    let (ns, failed) = run(&pool, workers, variant == 1);
                    sample[variant] = ns;
                    retries[variant] = retries[variant].max(failed);
                }
            }
            let mut first = times.map(|row| row[0]);
            let mut second = times.map(|row| row[1]);
            first.sort_by(f64::total_cmp);
            second.sort_by(f64::total_cmp);
            let a = first[3];
            let b = second[3];
            println!(
                "{size},{workers},{a:.3},{b:.3},{:.3},{},{}",
                a / b,
                retries[0],
                retries[1]
            );
        }
    }
}
