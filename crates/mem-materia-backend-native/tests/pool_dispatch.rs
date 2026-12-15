#![cfg(feature = "runtime-dispatch")]

use core::alloc::Layout;
use mem_materia_backend_native::{
    AlignedPool, PoolError,
    hardware::{Capability, features},
};

#[test]
fn policy_is_immutable_and_cannot_enable_unsupported_features() {
    let layout = Layout::from_size_align(64, 64).unwrap();
    let auto = AlignedPool::new(layout, 64).unwrap();
    let portable = AlignedPool::new_with_disabled(layout, 64, Capability::BMI2).unwrap();
    assert!(features().contains(auto.batch_capability()));
    assert_eq!(portable.batch_capability(), Capability::NONE);
    assert_eq!(auto.clone().batch_capability(), auto.batch_capability());
    assert_eq!(portable.clone().batch_capability(), Capability::NONE);
    #[cfg(all(target_arch = "x86_64", not(miri)))]
    assert_eq!(
        auto.batch_capability(),
        if features().contains(Capability::BMI2) {
            Capability::BMI2
        } else {
            Capability::NONE
        }
    );
}

#[test]
fn policy_preserves_exact_slot_order_and_contents() {
    let layout = Layout::from_size_align(17, 64).unwrap();
    for size in [1, 7, usize::BITS as usize + 3] {
        let auto = AlignedPool::new(layout, size).unwrap();
        let portable = AlignedPool::new_with_disabled(layout, size, Capability::BMI2).unwrap();
        for mask in 0..256_usize {
            let mut lhs: Vec<_> = (0..size)
                .map(|_| Some(auto.try_borrow().unwrap()))
                .collect();
            let mut rhs: Vec<_> = (0..size)
                .map(|_| Some(portable.try_borrow().unwrap()))
                .collect();
            let base_a = lhs[0].as_ref().unwrap().as_ref().as_ptr().addr();
            let base_b = rhs[0].as_ref().unwrap().as_ref().as_ptr().addr();
            for index in 0..size {
                lhs[index].as_mut().unwrap().as_mut().fill(index as u8 + 1);
                rhs[index].as_mut().unwrap().as_mut().fill(index as u8 + 1);
                if mask & (1 << (index % 8)) != 0 {
                    drop(lhs[index].take());
                    drop(rhs[index].take());
                }
            }
            for limit in [0, 1, 4, 8, usize::MAX] {
                match (
                    auto.try_borrow_group(limit),
                    portable.try_borrow_group(limit),
                ) {
                    (Ok(a), Ok(b)) => {
                        assert_eq!(a.len(), b.len());
                        for (x, y) in a.chunks().zip(b.chunks()) {
                            assert_eq!(x.as_ptr().addr() - base_a, y.as_ptr().addr() - base_b);
                            assert_eq!(x, &[0; 17]);
                            assert_eq!(x, y);
                        }
                    }
                    (Err(PoolError::Exhausted), Err(PoolError::Exhausted)) => {}
                    other => panic!("policy mismatch: {other:?}"),
                }
            }
            for (index, lease) in lhs.iter().enumerate() {
                if let Some(lease) = lease {
                    assert_eq!(lease.as_ref(), &[index as u8 + 1; 17]);
                    assert_eq!(lease.as_ref(), rhs[index].as_ref().unwrap().as_ref());
                }
            }
        }
    }
}
