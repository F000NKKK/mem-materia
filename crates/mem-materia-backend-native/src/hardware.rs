//! Native CPU/OS feature detection, available with runtime-dispatch.

use mem_materia_platform::{Capability, CapabilityProvider};
use std::sync::OnceLock;

static FEATURES: OnceLock<Capability> = OnceLock::new();

/// Native CPU/OS capability provider backed by the shared process snapshot.
#[derive(Clone, Copy, Debug, Default)]
pub struct NativeCapabilities;

impl CapabilityProvider for NativeCapabilities {
    fn capabilities(&self) -> Capability {
        features()
    }
}

/// Returns the cached process-level usable CPU feature snapshot.
///
/// Rust's standard detector checks the CPU and required OS vector-state
/// support. This snapshot follows that detector's process-level contract.
/// Unsupported architectures and Miri use the portable empty set.
pub fn features() -> Capability {
    *FEATURES.get_or_init(detect)
}

#[cfg(all(any(target_arch = "x86", target_arch = "x86_64"), not(miri)))]
fn detect() -> Capability {
    let mut features = Capability::NONE;
    macro_rules! detect {
        ($name:tt, $feature:ident) => {
            if std::is_x86_feature_detected!($name) {
                features = features.union(Capability::$feature);
            }
        };
    }
    detect!("sse2", SSE2);
    detect!("ssse3", SSSE3);
    detect!("sse4.1", SSE41);
    detect!("sse4.2", SSE42);
    detect!("avx", AVX);
    detect!("avx2", AVX2);
    detect!("avx512f", AVX512F);
    detect!("avx512bw", AVX512BW);
    detect!("avx512vl", AVX512VL);
    detect!("bmi1", BMI1);
    detect!("bmi2", BMI2);
    detect!("popcnt", POPCNT);
    detect!("aes", X86_AES);
    detect!("pclmulqdq", PCLMULQDQ);
    features
}

#[cfg(all(target_arch = "aarch64", not(miri)))]
fn detect() -> Capability {
    let mut features = Capability::NONE;
    if std::arch::is_aarch64_feature_detected!("neon") {
        features = features.union(Capability::NEON);
    }
    if std::arch::is_aarch64_feature_detected!("aes") {
        features = features.union(Capability::ARM_AES);
    }
    if std::arch::is_aarch64_feature_detected!("crc") {
        features = features.union(Capability::ARM_CRC32);
    }
    features
}

#[cfg(any(
    miri,
    not(any(target_arch = "x86", target_arch = "x86_64", target_arch = "aarch64"))
))]
fn detect() -> Capability {
    Capability::NONE
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cached_features_agree_across_threads() {
        assert_eq!(NativeCapabilities.capabilities(), features());
        assert!(NativeCapabilities.supports(Capability::NONE));
        let expected = features();
        std::thread::scope(|scope| {
            for _ in 0..8 {
                scope.spawn(move || {
                    for _ in 0..128 {
                        assert_eq!(features(), expected);
                    }
                });
            }
        });
    }

    #[cfg(all(any(target_arch = "x86", target_arch = "x86_64"), not(miri)))]
    #[test]
    fn x86_capabilities_match_standard_detection() {
        let f = features();
        assert_eq!(
            f.contains(Capability::BMI2),
            std::is_x86_feature_detected!("bmi2")
        );
        assert_eq!(
            f.contains(Capability::AVX2),
            std::is_x86_feature_detected!("avx2")
        );
        assert_eq!(
            f.contains(Capability::AVX512F),
            std::is_x86_feature_detected!("avx512f")
        );
        assert_eq!(
            f.contains(Capability::AVX512BW),
            std::is_x86_feature_detected!("avx512bw")
        );
    }
}
