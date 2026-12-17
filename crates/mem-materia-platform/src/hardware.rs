//! Portable hardware capability sets and priority-based implementation selection.
//!
//! A feature set is a value, not evidence that arbitrary unsafe code is
//! executable. Native providers must obtain trustworthy CPU/OS capabilities
//! before invoking instruction-specific kernels.

pub use cap_potentia::{CapabilityProvider, DescribedSet};

cap_potentia::capabilities! {
    /// CPU instruction capabilities usable by a native provider.
    pub Capability: u32 {
        /// x86 SSE2 (128-bit vectors).
        SSE2 = 1 << 0,
        /// x86 AVX (OS-enabled YMM state).
        AVX = 1 << 4,
        /// x86 AVX2.
        AVX2 = 1 << 5,
        /// x86 AVX-512 foundation (OS-enabled ZMM state).
        AVX512F = 1 << 6,
        /// x86 AVX-512 byte and word instructions.
        AVX512BW = 1 << 7,
        /// x86 AVX-512 vector-length extensions.
        AVX512VL = 1 << 8,
        /// x86 BMI1.
        BMI1 = 1 << 9,
        /// x86 BMI2.
        BMI2 = 1 << 10,
        /// x86 population count.
        POPCNT = 1 << 11,
        /// AArch64 Advanced SIMD.
        NEON = 1 << 14,
    }
}

/// A typed implementation and all CPU features that it requires.
#[derive(Clone, Copy, Debug)]
pub struct Candidate<T> {
    required: Capability,
    implementation: T,
}

impl<T> Candidate<T> {
    /// Describes an implementation without invoking it.
    #[inline]
    pub const fn new(required: Capability, implementation: T) -> Self {
        Self {
            required,
            implementation,
        }
    }
}

/// Chooses the first fully supported implementation in caller priority order.
///
/// Returns the explicit fallback when no candidate matches. The ordering is
/// policy, not hardware detection: the widest vector need not be fastest.
/// This function allocates nothing and does not execute the implementation.
#[inline]
pub fn select<T: Copy>(available: Capability, candidates: &[Candidate<T>], fallback: T) -> T {
    candidates
        .iter()
        .find(|candidate| available.contains(candidate.required))
        .map_or(fallback, |candidate| candidate.implementation)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_feature_combinations_respect_requirements_and_priority() {
        let f = [
            Capability::AVX,
            Capability::AVX2,
            Capability::AVX512F,
            Capability::AVX512BW,
            Capability::AVX512VL,
            Capability::BMI1,
            Capability::BMI2,
            Capability::NEON,
            Capability::SSE2,
            Capability::POPCNT,
        ];
        for mask in 0..1024_u32 {
            let available = f
                .iter()
                .enumerate()
                .filter(|(index, _)| mask & (1 << *index) != 0)
                .fold(Capability::empty(), |set, (_, feature)| set.union(*feature));
            let candidates = [
                Candidate::new(f[2].union(f[3]).union(f[4]), 3),
                Candidate::new(f[0].union(f[1]), 2),
                Candidate::new(f[5].union(f[6]), 1),
                Candidate::new(f[7], 4),
                Candidate::new(f[8].union(f[9]), 5),
                Candidate::new(f[9], 6),
            ];
            let expected = if mask & 0b11100 == 0b11100 {
                3
            } else if mask & 0b11 == 0b11 {
                2
            } else if mask & 0b1100000 == 0b1100000 {
                1
            } else if mask & 0b10000000 != 0 {
                4
            } else if mask & 0b1100000000 == 0b1100000000 {
                5
            } else if mask & 0b1000000000 != 0 {
                6
            } else {
                0
            };
            assert_eq!(select(available, &candidates, 0), expected);
            for (index, flag) in f.iter().enumerate() {
                assert_eq!(available.contains(*flag), mask & (1 << index) != 0);
                assert!(!available.difference(*flag).contains(*flag));
            }
        }
    }

    #[test]
    fn metadata_covers_every_declared_flag() {
        let mut combined = Capability::empty();
        for flag in Capability::FLAGS {
            assert_eq!(flag.value.count(), 1);
            assert!(!combined.intersects(flag.value));
            combined |= flag.value;
        }
        assert_eq!(combined, Capability::ALL);
    }

    #[test]
    fn declared_mask_rejects_reserved_bits() {
        assert_eq!(Capability::ALL.count(), 10);
        assert_eq!(
            Capability::from_bits(Capability::ALL.bits()),
            Some(Capability::ALL)
        );
        for bit in 0..32 {
            let raw = 1_u32 << bit;
            assert_eq!(
                Capability::from_bits(raw).is_some(),
                Capability::ALL.bits() & raw != 0
            );
        }
    }

    #[test]
    fn policy_can_disable_features_and_prefer_narrower_kernels() {
        let available = Capability::AVX2.union(Capability::AVX512F);
        let candidates = [
            Candidate::new(Capability::AVX2, 256),
            Candidate::new(Capability::AVX512F, 512),
        ];
        assert_eq!(select(available, &candidates, 0), 256);
        assert_eq!(
            select(available.difference(Capability::AVX2), &candidates, 0),
            512
        );
        assert_eq!(available.intersection(Capability::AVX2), Capability::AVX2);
        assert_eq!(select(available, &[], 0), 0);
        assert!(available.contains(Capability::empty()));
    }
}
