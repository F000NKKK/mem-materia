//! Concurrent pool acquisition; thread construction is outside the timed interval.

use std::{alloc::Layout, hint::black_box, sync::Barrier, thread, time::Instant};

use mem_materia_backend_native::{AlignedPool, PoolError};

const PER_WORKER: usize = 32_768;

fn run(pool: &AlignedPool, workers: usize, near: bool) -> (f64, usize) {
    let start = Barrier::new(workers + 1);
    let finish = Barrier::new(workers + 1);
    thread::scope(|scope| {
        let mut handles = Vec::with_capacity(workers);
        for worker in 0..workers {
            let start = &start;
            let finish = &finish;
            handles.push(scope.spawn(move || {
                let _hint = worker * usize::BITS as usize;
                let mut retries = 0;
                start.wait();
                for _ in 0..PER_WORKER {
                    let mut lease = loop {
                        let result = if near {
                            pool.try_acquire_near(_hint)
                        } else {
                            pool.try_acquire()
                        };
                        match result {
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
                finish.wait();
                retries
            }));
        }
        let time = Instant::now();
        start.wait();
        finish.wait();
        let elapsed = time.elapsed().as_secs_f64() * 1e9 / (PER_WORKER * workers) as f64;
        let retries = handles
            .into_iter()
            .map(|handle| handle.join().unwrap())
            .sum();
        (elapsed, retries)
    })
}

fn main() {
    println!("case,bytes,workers,median_ns_per_op,max_retries");
    for workers in [1, 2, 4, 8] {
        for bytes in [64, 4096] {
            let pool = AlignedPool::new(
                Layout::from_size_align(bytes, 64).unwrap(),
                workers * usize::BITS as usize,
            )
            .unwrap();
            for (name, near) in [("default", false), ("near", true)] {
                run(&pool, workers, near);
                let mut samples = [0.0; 5];
                let mut retries = 0;
                for sample in &mut samples {
                    let (time, failed) = run(&pool, workers, near);
                    *sample = time;
                    retries = retries.max(failed);
                }
                samples.sort_by(f64::total_cmp);
                println!("{name},{bytes},{workers},{:.3},{retries}", samples[2]);
            }
        }
    }
}
