//! Select the slot-selection kernel once, outside the acquisition loop.

use super::bits;
use mem_materia_platform::Capability;

type Kernel = unsafe fn(usize, usize) -> usize;

#[derive(Clone, Copy)]
pub(super) struct Selector {
    kernel: Kernel,
    required: Capability,
}

impl Selector {
    pub(super) fn detect(disabled: Capability) -> Self {
        let fallback = Self {
            kernel: if disabled.contains(Capability::BMI2) {
                bits::portable
            } else {
                bits::select
            },
            required: Capability::NONE,
        };
        #[cfg(all(target_arch = "x86_64", not(miri)))]
        {
            use mem_materia_platform::hardware::{Candidate, select};

            let candidates = [Candidate::new(
                Capability::BMI2,
                Self {
                    kernel: pdep,
                    required: Capability::BMI2,
                },
            )];
            select(
                crate::hardware::features().without(disabled),
                &candidates,
                fallback,
            )
        }
        #[cfg(not(all(target_arch = "x86_64", not(miri))))]
        {
            fallback
        }
    }

    pub(super) fn required(&self) -> Capability {
        self.required
    }

    #[inline]
    pub(super) fn select(&self, free: usize, limit: usize) -> usize {
        // SAFETY: the private constructor selects the specialized kernel
        // only after trusted CPU/OS detection. The fallback is safe Rust.
        unsafe { (self.kernel)(free, limit) }
    }
}

#[cfg(all(target_arch = "x86_64", not(miri)))]
#[target_feature(enable = "bmi2")]
unsafe fn pdep(free: usize, limit: usize) -> usize {
    // SAFETY: this kernel requires BMI2. The intrinsic was unsafe at the
    // supported Rust 1.85 MSRV and is safe inside target_feature on newer Rust.
    #[allow(unused_unsafe)]
    unsafe {
        core::arch::x86_64::_pdep_u64(bits::low_mask(limit) as u64, free as u64) as usize
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detected_kernel_matches_reference_for_machine_word_masks() {
        let selected = Selector::detect(Capability::NONE);
        let portable = Selector::detect(Capability::BMI2);
        assert_eq!(portable.required(), Capability::NONE);
        assert!(crate::hardware::features().contains(selected.required()));
        let mut state = 0x9e37_79b9_usize;
        for _ in 0..4096 {
            state ^= state.wrapping_shl(13);
            state ^= state.wrapping_shr(7);
            state ^= state.wrapping_shl(17);
            for limit in [0, 1, 4, 8, 16, 32, usize::BITS as usize, usize::MAX] {
                let expected = bits::portable(state, limit);
                assert_eq!(selected.select(state, limit), expected);
                assert_eq!(portable.select(state, limit), expected);
            }
        }
    }
}
