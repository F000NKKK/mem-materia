//! Select the slot-selection kernel once, outside the acquisition loop.

use super::bits;

type Kernel = unsafe fn(usize, usize) -> usize;

#[derive(Clone, Copy)]
pub(super) struct Selector(Kernel);

impl Selector {
    pub(super) fn detect() -> Self {
        #[cfg(all(target_arch = "x86_64", not(miri)))]
        {
            use mem_materia_platform::hardware::{Candidate, CpuFeatures, select};

            let candidates = [Candidate::new(CpuFeatures::BMI2, pdep as Kernel)];
            Self(select(
                crate::hardware::features(),
                &candidates,
                bits::select as Kernel,
            ))
        }
        #[cfg(not(all(target_arch = "x86_64", not(miri))))]
        {
            Self(bits::select)
        }
    }

    #[inline]
    pub(super) fn select(&self, free: usize, limit: usize) -> usize {
        // SAFETY: the private constructor selects the specialized kernel
        // only after trusted CPU/OS detection. The fallback is safe Rust.
        unsafe { (self.0)(free, limit) }
    }
}

#[cfg(all(target_arch = "x86_64", not(miri)))]
#[target_feature(enable = "bmi2")]
unsafe fn pdep(free: usize, limit: usize) -> usize {
    core::arch::x86_64::_pdep_u64(bits::low_mask(limit) as u64, free as u64) as usize
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detected_kernel_matches_reference_for_machine_word_masks() {
        let selected = Selector::detect();
        let mut state = 0x9e37_79b9_usize;
        for _ in 0..4096 {
            state ^= state.wrapping_shl(13);
            state ^= state.wrapping_shr(7);
            state ^= state.wrapping_shl(17);
            for limit in [0, 1, 4, 8, 16, 32, usize::BITS as usize, usize::MAX] {
                assert_eq!(selected.select(state, limit), bits::select(state, limit));
            }
        }
    }
}
