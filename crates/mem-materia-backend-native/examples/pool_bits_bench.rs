//! Compare bit selection algorithms on the same deterministic workloads.
use std::{hint::black_box, time::Instant};

#[path = "../src/pool/bits.rs"]
mod bits;

const COUNT: usize = 262_144;
const WORDS: usize = 4096;

#[inline]
fn baseline(free: usize, limit: usize) -> usize {
    if free.count_ones() as usize <= limit {
        return free;
    }
    let mut remaining = free;
    for _ in 0..limit {
        remaining &= remaining - 1;
    }
    free ^ remaining
}

fn measure<const NEW: bool>(masks: &[usize], limit: usize) -> (f64, usize) {
    let mut checksum = 0;
    let start = Instant::now();
    for index in 0..COUNT {
        let mask = black_box(masks[index & (WORDS - 1)]);
        let limit = black_box(limit);
        let selected = if NEW {
            bits::select(mask, limit)
        } else {
            baseline(mask, limit)
        };
        checksum ^= black_box(selected).rotate_left((index % usize::BITS as usize) as u32);
    }
    (start.elapsed().as_secs_f64() * 1e9 / COUNT as f64, checksum)
}

fn main() {
    println!("case,limit,baseline_ns,candidate_ns,speedup");
    let mut state = 0x9e37_79b9_usize;
    let random: Vec<_> = (0..WORDS)
        .map(|_| {
            state ^= state.wrapping_shl(13);
            state ^= state.wrapping_shr(7);
            state ^= state.wrapping_shl(17);
            state
        })
        .collect();
    let dense: Vec<_> = (0..WORDS)
        .map(|i| usize::MAX << (i % (usize::BITS as usize / 4)))
        .collect();
    let sparse: Vec<_> = random.iter().map(|mask| mask & (usize::MAX / 3)).collect();
    for (name, masks) in [("dense", dense), ("random", random), ("sparse", sparse)] {
        for limit in [1, 4, 8, 16, 32, 64] {
            for &mask in &masks {
                assert_eq!(baseline(mask, limit), bits::select(mask, limit));
            }
            let mut a = [0.0; 7];
            let mut b = [0.0; 7];
            measure::<false>(&masks, limit);
            measure::<true>(&masks, limit);
            for i in 0..7 {
                let (old, new) = if i % 2 == 0 {
                    (
                        measure::<false>(&masks, limit),
                        measure::<true>(&masks, limit),
                    )
                } else {
                    let new = measure::<true>(&masks, limit);
                    (measure::<false>(&masks, limit), new)
                };
                assert_eq!(old.1, new.1);
                a[i] = old.0;
                b[i] = new.0;
            }
            a.sort_by(f64::total_cmp);
            b.sort_by(f64::total_cmp);
            println!("{name},{limit},{:.3},{:.3},{:.3}", a[3], b[3], a[3] / b[3]);
        }
    }
}
