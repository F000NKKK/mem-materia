//! Select the lowest requested number of available slot bits.

const BITS: usize = usize::BITS as usize;

#[inline]
pub(super) fn low_mask(limit: usize) -> usize {
    if limit >= BITS {
        usize::MAX
    } else {
        (1 << limit) - 1
    }
}

// The compiler may inline this into the CAS loop. No runtime feature
// detection, extra allocation or state is required.
#[inline]
pub(super) fn select(free: usize, limit: usize) -> usize {
    #[cfg(all(target_arch = "x86_64", target_feature = "bmi2", not(miri)))]
    {
        // SAFETY: this binary was explicitly compiled with BMI2 enabled.
        // PDEP deposits the low bits into the available positions.
        // Rust 1.85 requires this unsafe block; newer Rust does not.
        #[allow(unused_unsafe)]
        unsafe {
            core::arch::x86_64::_pdep_u64(low_mask(limit) as u64, free as u64) as usize
        }
    }
    #[cfg(not(all(target_arch = "x86_64", target_feature = "bmi2", not(miri))))]
    {
        portable(free, limit)
    }
}

#[cfg(any(
    test,
    feature = "runtime-dispatch",
    not(all(target_arch = "x86_64", target_feature = "bmi2", not(miri)))
))]
#[inline]
pub(super) fn portable(free: usize, limit: usize) -> usize {
    if limit == 0 || free == 0 {
        return 0;
    }
    if limit == 1 {
        return free & free.wrapping_neg();
    }
    if limit >= BITS {
        return free;
    }
    // A dense low run is common after a group is returned. Check that
    // all requested positions exist before considering the sparse path.
    let start = free.trailing_zeros() as usize;
    if limit <= BITS - start {
        let run = low_mask(limit) << start;
        if free & run == run {
            return run;
        }
    }
    let count = free.count_ones() as usize;
    if count <= limit {
        return free;
    }
    let excess = count - limit;
    // Near a full selection, clearing the few highest set bits costs
    // less than removing all the requested low bits. The selected
    // word stays nonzero throughout this loop because limit > 0.
    if excess <= limit / 2 {
        let mut selected = free;
        for _ in 0..excess {
            let highest = BITS - 1 - selected.leading_zeros() as usize;
            selected ^= 1 << highest;
        }
        return selected;
    }
    let mut remaining = free;
    for _ in 0..limit {
        remaining &= remaining - 1;
    }
    free ^ remaining
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model(free: usize, limit: usize) -> usize {
        let mut selected = 0;
        let mut count = 0;
        for bit in 0..BITS {
            if count == limit {
                break;
            }
            if free & (1 << bit) != 0 {
                selected |= 1 << bit;
                count += 1;
            }
        }
        selected
    }

    fn check(free: usize, limit: usize) {
        let expected = model(free, limit);
        assert_eq!(portable(free, limit), expected);
        assert_eq!(select(free, limit), expected);
    }

    #[test]
    fn exhaustive_small_masks_and_limits() {
        let bits = if cfg!(miri) { 8 } else { 16 };
        for mask in 0..(1_usize << bits) {
            for limit in 0..=bits + 1 {
                check(mask, limit);
            }
        }
    }

    #[test]
    fn full_word_shifted_runs_and_sparse_boundaries() {
        for start in 0..BITS {
            for count in 0..=BITS - start {
                let mask = low_mask(count) << start;
                for limit in [0, 1, 2, count, count + 1, BITS, usize::MAX] {
                    check(mask, limit);
                }
            }
        }
        for mask in [0, usize::MAX, usize::MAX / 3, !(usize::MAX / 3)] {
            for limit in 0..=BITS + 1 {
                check(mask, limit);
            }
        }
    }

    #[test]
    fn near_full_selection_removes_only_highest_available_bits() {
        for mask in [
            usize::MAX,
            usize::MAX / 3,
            !(usize::MAX / 3),
            usize::MAX ^ (1 << (BITS / 2)),
        ] {
            let count = mask.count_ones() as usize;
            for omitted in 0..count {
                let limit = count - omitted;
                check(mask, limit);
                let mut expected = mask;
                for _ in 0..omitted {
                    expected ^= 1 << (BITS - 1 - expected.leading_zeros() as usize);
                }
                assert_eq!(portable(mask, limit), expected);
            }
        }
    }

    #[test]
    fn deterministic_machine_word_masks() {
        let mut state = 0x9e37_79b9_usize;
        let rounds = if cfg!(miri) { 256 } else { 65_536 };
        for _ in 0..rounds {
            state ^= state.wrapping_shl(13);
            state ^= state.wrapping_shr(7);
            state ^= state.wrapping_shl(17);
            for limit in [0, 1, 4, 8, 16, 32, BITS, usize::MAX] {
                check(state, limit);
            }
        }
    }
}
