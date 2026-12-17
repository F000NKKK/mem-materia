//! Measures insertion and removal in the same fixed-capacity typed pool.

use std::{
    hint::black_box,
    sync::{Barrier, OnceLock},
    thread,
    time::{Duration, Instant},
};

use mem_materia_backend_native::ShardedGenerationalPool;

const CAPACITY: usize = 64;
const WARMUP: usize = 10_000;

fn churn<const HINTED: bool>(
    pool: &ShardedGenerationalPool<[usize; 2]>,
    worker: usize,
    pairs: usize,
) -> u64 {
    let mut retries = 0;
    for pair in 0..pairs {
        let expected = [worker, pair];
        let mut value = black_box(expected);
        let key = loop {
            let inserted = if HINTED {
                pool.try_insert_from(worker, value)
            } else {
                pool.try_insert(value)
            };
            match inserted {
                Ok(key) => break key,
                Err(returned) => {
                    value = returned;
                    retries += 1;
                    if retries % 64 == 0 {
                        thread::yield_now();
                    } else {
                        std::hint::spin_loop();
                    }
                }
            }
        };
        assert_eq!(pool.remove(black_box(key)), Some(expected));
    }
    retries
}

fn measure<const HINTED: bool>(workers: usize, shards: usize, pairs: usize) -> (Duration, u64) {
    let pool = ShardedGenerationalPool::try_new(CAPACITY, shards).expect("preallocate pool");
    let warmed = Barrier::new(workers + 1);
    let start = OnceLock::new();
    let (end, retries) = thread::scope(|scope| {
        let handles: Vec<_> = (0..workers)
            .map(|worker| {
                let (pool, warmed, start) = (&pool, &warmed, &start);
                scope.spawn(move || {
                    churn::<HINTED>(pool, worker, WARMUP);
                    warmed.wait();
                    let _ = start.wait();
                    let retries = churn::<HINTED>(pool, worker, pairs);
                    (Instant::now(), retries)
                })
            })
            .collect();
        warmed.wait();
        let _ = start.set(Instant::now());
        handles
            .into_iter()
            .fold((None, 0), |(latest, retries), handle| {
                let (time, local) = handle.join().expect("worker completed");
                (
                    Some(latest.map_or(time, |old: Instant| old.max(time))),
                    retries + local,
                )
            })
    });
    let elapsed = end.unwrap().duration_since(*start.get().unwrap());
    // Ensure every worker returned its slots; do not time the check.
    let keys: Vec<_> = (0..CAPACITY)
        .map(|index| pool.try_insert([index, 0]).expect("capacity retained"))
        .collect();
    for (index, key) in keys.into_iter().enumerate() {
        assert_eq!(pool.remove(key), Some([index, 0]));
    }
    (elapsed, retries)
}

fn main() {
    let mut args = std::env::args().skip(1);
    let count = |arg: Option<String>, default| {
        arg.map_or(default, |n| {
            n.parse::<u32>()
                .ok()
                .filter(|&n| n != 0)
                .expect("expected a positive integer") as usize
        })
    };
    let pairs = count(args.next(), 150_000);
    let samples = count(args.next(), 6);
    assert!(
        args.next().is_none(),
        "usage: sharded_slots_bench [pairs per worker] [samples]"
    );
    println!("sample,workers,shards,routing,pairs,elapsed_ns,pairs_per_sec,retries");
    let cases = [(1, 1, false), (4, 1, false), (4, 4, false), (4, 4, true)];
    for sample in 0..samples {
        for offset in 0..cases.len() {
            let (workers, shards, hinted) = cases[(sample + offset) % cases.len()];
            let (elapsed, retries) = if hinted {
                measure::<true>(workers, shards, pairs)
            } else {
                measure::<false>(workers, shards, pairs)
            };
            let pairs = workers as u64 * pairs as u64;
            let routing = if hinted { "worker-hint" } else { "round-robin" };
            println!(
                "{sample},{workers},{shards},{routing},{pairs},{},{:.0},{retries}",
                elapsed.as_nanos(),
                pairs as f64 / elapsed.as_secs_f64()
            );
        }
    }
}
