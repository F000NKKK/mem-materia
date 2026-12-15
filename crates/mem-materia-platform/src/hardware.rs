//! Portable hardware capability sets and priority-based implementation selection.
//!
//! A feature set is a value, not evidence that arbitrary unsafe code is
//! executable. Native providers must obtain trustworthy CPU/OS capabilities
//! before invoking instruction-specific kernels.

/// CPU instruction capabilities usable by a native provider.
///
/// This is Materia's domain-local capability type, not a cross-library ABI.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Capability(u32);

impl Capability {
    /// No optional hardware capabilities.
    pub const NONE: Self = Self(0);
    /// x86 SSE2 (128-bit vectors).
    pub const SSE2: Self = Self(1 << 0);
    /// x86 AVX (OS-enabled YMM state).
    pub const AVX: Self = Self(1 << 4);
    /// x86 AVX2.
    pub const AVX2: Self = Self(1 << 5);
    /// x86 AVX-512 foundation (OS-enabled ZMM state).
    pub const AVX512F: Self = Self(1 << 6);
    /// x86 AVX-512 byte and word instructions.
    pub const AVX512BW: Self = Self(1 << 7);
    /// x86 AVX-512 vector-length extensions.
    pub const AVX512VL: Self = Self(1 << 8);
    /// x86 BMI1.
    pub const BMI1: Self = Self(1 << 9);
    /// x86 BMI2.
    pub const BMI2: Self = Self(1 << 10);
    /// x86 population count.
    pub const POPCNT: Self = Self(1 << 11);
    /// AArch64 Advanced SIMD.
    pub const NEON: Self = Self(1 << 14);

    /// Combines independent requirements.
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// Retains only shared capabilities.
    pub const fn intersection(self, other: Self) -> Self {
        Self(self.0 & other.0)
    }

    /// Whether every required feature is present.
    pub const fn contains(self, required: Self) -> bool {
        self.0 & required.0 == required.0
    }

    /// Removes capabilities, for example to apply a conservative policy.
    pub const fn without(self, disabled: Self) -> Self {
        Self(self.0 & !disabled.0)
    }
}

/// Reports the capabilities observed by this backend.
pub trait CapabilityProvider {
    /// Returns usable capabilities, without exposing a detector implementation.
    fn capabilities(&self) -> Capability;

    /// Whether every requested capability is available.
    fn supports(&self, required: Capability) -> bool {
        self.capabilities().contains(required)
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
                .fold(Capability::NONE, |set, (_, feature)| set.union(*feature));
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
                assert!(!available.without(*flag).contains(*flag));
            }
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
            select(available.without(Capability::AVX2), &candidates, 0),
            512
        );
        assert_eq!(available.intersection(Capability::AVX2), Capability::AVX2);
        assert_eq!(select(available, &[], 0), 0);
        assert!(available.contains(Capability::NONE));
    }
}
