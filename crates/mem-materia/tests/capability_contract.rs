use mem_materia::platform::{Capability, CapabilityProvider};

struct Synthetic;

impl CapabilityProvider for Synthetic {
    type Set = Capability;

    fn capabilities(&self) -> Capability {
        Capability::BMI1
    }
}

#[test]
fn public_provider_reports_missing_capabilities() {
    assert!(Synthetic.supports(Capability::BMI1));
    let requested = Capability::BMI1.union(Capability::BMI2);
    let error = Synthetic.require(requested).unwrap_err();
    assert_eq!(error.missing(), Capability::BMI2);
    assert_eq!(error.available(), Capability::BMI1);
    assert_eq!(error.requested(), requested);
}

#[cfg(feature = "runtime-dispatch")]
#[test]
fn native_provider_and_disabled_pool_share_the_public_domain() {
    use core::alloc::Layout;
    use mem_materia::native::{SlabPool, hardware::NativeCapabilities};

    let available: Capability = NativeCapabilities.capabilities();
    let pool = SlabPool::new_with_disabled(
        Layout::from_size_align(64, 64).unwrap(),
        8,
        Capability::ALL,
    )
    .unwrap();
    assert!(pool.batch_capability().is_empty());
    assert!(available.contains(pool.batch_capability()));
}
