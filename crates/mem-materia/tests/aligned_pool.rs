#![cfg(feature = "aligned-pool")]

use core::{alloc::Layout, num::NonZeroUsize};
use mem_materia::{Buffer, PoolError, SharedBuffer, native::AlignedPool};

fn pool(count: usize) -> AlignedPool {
    AlignedPool::new(
        Layout::from_size_align(4097, 64).unwrap(),
        NonZeroUsize::new(count).unwrap(),
    )
    .unwrap()
}

#[test]
fn shared_views_hold_credit_until_the_final_cross_thread_release() {
    let pool = pool(1);
    let mut lease = pool.try_acquire().unwrap().unwrap();
    let pointer = lease.as_ref().as_ptr() as usize;
    assert_eq!(pointer % 64, 0);
    lease.as_mut().fill(42);
    let mut tail = SharedBuffer::from_owned(Buffer::new(lease));
    let head = tail.split_to(16).unwrap();
    drop(tail);
    assert!(pool.try_acquire().unwrap().is_none());
    std::thread::spawn(move || {
        assert_eq!(head.as_ref(), &[42; 16]);
    })
    .join()
    .unwrap();
    let recycled = pool.try_acquire().unwrap().unwrap();
    assert_eq!(recycled.as_ref().as_ptr() as usize, pointer);
    assert_eq!(recycled.as_ref().len(), 4097);
    assert!(recycled.as_ref().iter().all(|&b| b == 0));
}

#[test]
fn reclaim_releases_idle_storage_but_does_not_invalidate_checked_out_storage() {
    let pool = pool(2);
    let mut held = pool.try_acquire().unwrap().unwrap();
    held.as_mut()[8] = 9;
    let idle = pool.try_acquire().unwrap().unwrap();
    assert!(pool.try_acquire().unwrap().is_none());
    drop(idle);
    assert_eq!(pool.reclaim_idle(), 1);
    assert_eq!(pool.reclaim_idle(), 0);
    assert_eq!(held.as_ref()[8], 9);
    assert!(pool.try_acquire().unwrap().is_some());
    drop(pool);
    assert_eq!(held.as_ref()[8], 9);
}

#[test]
fn concurrent_leases_cannot_exceed_the_slot_budget() {
    let pool = pool(2);
    let hold = std::sync::Barrier::new(8);
    let admitted = std::sync::atomic::AtomicUsize::new(0);
    std::thread::scope(|scope| {
        for _ in 0..8 {
            scope.spawn(|| {
                let storage = pool.try_acquire().unwrap();
                if storage.is_some() {
                    admitted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                }
                hold.wait();
                drop(storage);
            });
        }
    });
    assert_eq!(admitted.into_inner(), 2);
    assert_eq!(pool.max_payload_bytes(), 8194);
    assert_eq!(pool.reclaim_idle(), 2);
}

#[test]
fn an_unrepresentable_pool_budget_fails_without_allocating_payloads() {
    let layout = Layout::from_size_align(isize::MAX as usize, 1).unwrap();
    let limit = NonZeroUsize::new(3).unwrap();
    assert!(matches!(
        AlignedPool::try_new(layout, limit),
        Err(PoolError::InvalidLayout)
    ));
    assert!(AlignedPool::new(layout, limit).is_err());
}

#[test]
fn unrepresentable_descriptor_layout_is_not_an_allocation_failure() {
    let layout = Layout::from_size_align(0, 1).unwrap();
    assert!(matches!(
        AlignedPool::try_new(layout, NonZeroUsize::MAX),
        Err(PoolError::InvalidLayout)
    ));
}

#[test]
fn typed_constructor_preserves_lazy_checkout_and_capacity() {
    let layout = Layout::from_size_align(8, 8).unwrap();
    let pool = AlignedPool::try_new(layout, NonZeroUsize::MIN).unwrap();
    assert_eq!(pool.max_payload_bytes(), 8);
    let lease = pool.try_acquire().unwrap().unwrap();
    assert!(pool.try_acquire().unwrap().is_none());
    drop(lease);
    assert!(pool.try_acquire().unwrap().is_some());
}
