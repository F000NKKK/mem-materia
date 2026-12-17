//! Measures one claim-and-remove pair in partial and full bitmap words.

#[cfg(target_has_atomic = "64")]
fn main() -> std::process::ExitCode {
    benchmark::run()
}

#[cfg(not(target_has_atomic = "64"))]
fn main() -> std::process::ExitCode {
    eprintln!("atomic_bitmap_bench requires 64-bit atomics");
    std::process::ExitCode::FAILURE
}

#[cfg(target_has_atomic = "64")]
mod benchmark {
    use std::{
        hint::black_box,
        num::NonZeroU32,
        process::ExitCode,
        sync::Barrier,
        thread,
        time::{Duration, Instant},
    };

    use mem_materia_backend_native::AtomicGenerationalPool;

    const WORD_BITS: usize = u64::BITS as usize;
    const WARMUP: u32 = 10_000;

    fn exercise(pool: &AtomicGenerationalPool, index: usize, value: NonZeroU32, pairs: u32) {
        for _ in 0..pairs {
            let key = pool
                .try_claim(index, value)
                .expect("worker owns this index");
            assert_eq!(pool.remove(black_box(key)), Some(value));
        }
    }

    fn measure(workers: usize, full: bool, pairs: u32) -> Duration {
        let value = NonZeroU32::MIN;
        let pool = AtomicGenerationalPool::try_new(workers * WORD_BITS).expect("create pool");
        let mut retained = Vec::new();
        if full {
            // Reserve every index except the one each worker churns.
            for worker in 0..workers {
                for offset in 1..WORD_BITS {
                    retained.push(
                        pool.try_claim(worker * WORD_BITS + offset, value)
                            .expect("prefill bitmap word"),
                    );
                }
            }
        }

        let barrier = Barrier::new(workers);
        let longest = thread::scope(|scope| {
            let mut threads = Vec::with_capacity(workers);
            for worker in 0..workers {
                let (pool, barrier) = (&pool, &barrier);
                threads.push(scope.spawn(move || {
                    let index = worker * WORD_BITS;
                    exercise(pool, index, value, WARMUP);
                    barrier.wait();
                    let start = Instant::now();
                    exercise(pool, index, value, pairs);
                    start.elapsed()
                }));
            }
            threads
                .into_iter()
                .map(|thread| thread.join().expect("worker completed"))
                .max()
                .expect("at least one worker")
        });
        for key in retained {
            assert_eq!(pool.remove(key), Some(value));
        }
        longest
    }

    pub(super) fn run() -> ExitCode {
        let mut args = std::env::args().skip(1);
        let pairs = args
            .next()
            .map_or(Ok(NonZeroU32::new(150_000).unwrap()), |s| s.parse());
        let samples = args
            .next()
            .map_or(Ok(NonZeroU32::new(6).unwrap()), |s| s.parse());
        let (Ok(pairs), Ok(samples), None) = (pairs, samples, args.next()) else {
            eprintln!("usage: atomic_bitmap_bench [pairs-per-worker] [samples]");
            return ExitCode::FAILURE;
        };
        if pairs.get() > u32::MAX - WARMUP {
            eprintln!("too many pairs per worker for one generation counter");
            return ExitCode::FAILURE;
        }
        println!("sample,workers,occupancy,pairs,elapsed_ns,ns_per_pair,pairs_per_second");
        // Alternate the case order so warm cores do not always favor one case.
        let cases = [(1, false), (1, true), (4, false), (4, true)];
        for sample in 0..samples.get() {
            for offset in 0..cases.len() {
                let index = if sample.is_multiple_of(2) {
                    offset
                } else {
                    cases.len() - 1 - offset
                };
                let (workers, full) = cases[index];
                let elapsed = measure(workers, full, pairs.get());
                let total = u64::from(pairs.get()) * workers as u64;
                let seconds = elapsed.as_secs_f64();
                let occupancy = if full { "full" } else { "partial" };
                println!(
                    "{},{workers},{occupancy},{total},{},{:.3},{:.0}",
                    sample + 1,
                    elapsed.as_nanos(),
                    seconds * 1e9 / total as f64,
                    total as f64 / seconds
                );
            }
        }
        ExitCode::SUCCESS
    }
}
