use std::{
    alloc::Layout,
    collections::HashSet,
    sync::{Arc, Barrier, Mutex},
};

use mem_materia_backend_native::{AlignedPool, PoolError};
use mem_materia_platform::StorageProvider;

#[test]
fn capacities_alignment_and_exact_reuse() {
    for capacity in [0, 1, 2, 63, 64, 65, 129] {
        for size in [0, 1, 17, 257] {
            for alignment in [1, 8, 64, 4096] {
                let layout = Layout::from_size_align(size, alignment).unwrap();
                let pool = AlignedPool::new(layout, capacity).unwrap();
                assert_eq!(pool.capacity(), capacity);
                assert_eq!(pool.slab_bytes(), layout.pad_to_align().size() * capacity);
                let mut leases = Vec::new();
                let mut addresses = HashSet::new();
                for index in 0..capacity {
                    let mut lease = pool.allocate(layout).unwrap();
                    assert_eq!(lease.as_ref().len(), size);
                    let address = lease.as_ref().as_ptr() as usize;
                    assert_eq!(address % alignment, 0);
                    if size != 0 {
                        assert!(addresses.insert(address));
                    }
                    assert!(lease.as_ref().iter().all(|&byte| byte == 0));
                    lease.as_mut().fill(index as u8 | 1);
                    leases.push(Some(lease));
                }
                assert_eq!(pool.try_acquire().unwrap_err(), PoolError::Exhausted);
                for lease in &mut leases {
                    let old = lease.take().unwrap();
                    let pointer = old.as_ref().as_ptr();
                    drop(old);
                    let replacement = pool.try_acquire().unwrap();
                    assert_eq!(replacement.as_ref().as_ptr(), pointer);
                    assert!(replacement.as_ref().iter().all(|&byte| byte == 0));
                    *lease = Some(replacement);
                }
            }
        }
    }
}

#[test]
fn invalid_layout_and_mismatched_request_do_not_consume_credits() {
    let layout = Layout::from_size_align(33, 64).unwrap();
    assert_eq!(
        AlignedPool::new(layout, usize::MAX).unwrap_err(),
        PoolError::InvalidLayout
    );
    let pool = AlignedPool::new(layout, 1).unwrap();
    assert_eq!(
        pool.allocate(Layout::from_size_align(32, 64).unwrap())
            .unwrap_err(),
        PoolError::LayoutMismatch
    );
    assert!(pool.try_acquire().is_ok());
}

#[test]
fn lease_outlives_pool_and_can_move_between_threads() {
    let pool = AlignedPool::new(Layout::from_size_align(17, 64).unwrap(), 1).unwrap();
    let mut lease = pool.try_acquire().unwrap();
    lease.as_mut().fill(42);
    drop(pool);
    std::thread::spawn(move || {
        assert_eq!(lease.as_ref(), &[42; 17]);
        lease.as_mut()[0] = 19;
        assert_eq!(lease.as_ref()[0], 19);
    })
    .join()
    .unwrap();
}

#[test]
fn concurrent_leases_never_overlap_and_all_credits_return() {
    const WORKERS: usize = 4;
    const ROUNDS: usize = 64;
    let pool = AlignedPool::new(Layout::from_size_align(33, 64).unwrap(), WORKERS).unwrap();
    let active = Mutex::new(HashSet::new());
    let barrier = Barrier::new(WORKERS);
    std::thread::scope(|scope| {
        for worker in 0..WORKERS {
            let pool = pool.clone();
            let active = &active;
            let barrier = &barrier;
            scope.spawn(move || {
                for _ in 0..ROUNDS {
                    barrier.wait();
                    let mut lease = pool.try_acquire().unwrap();
                    let address = lease.as_ref().as_ptr() as usize;
                    assert!(active.lock().unwrap().insert(address));
                    assert!(lease.as_ref().iter().all(|&byte| byte == 0));
                    lease.as_mut().fill(worker as u8 + 1);
                    barrier.wait();
                    assert_eq!(pool.try_acquire().unwrap_err(), PoolError::Exhausted);
                    assert!(lease.as_ref().iter().all(|&byte| byte == worker as u8 + 1));
                    barrier.wait();
                    assert!(active.lock().unwrap().remove(&address));
                    drop(lease);
                }
            });
        }
    });
    let all: Vec<_> = (0..WORKERS).map(|_| pool.try_acquire().unwrap()).collect();
    assert_eq!(pool.try_acquire().unwrap_err(), PoolError::Exhausted);
    drop(all);
    assert!(active.lock().unwrap().is_empty());
}

#[test]
fn release_on_unwind_and_cross_thread_reacquire() {
    let pool = Arc::new(AlignedPool::new(Layout::from_size_align(64, 64).unwrap(), 1).unwrap());
    let clone = pool.clone();
    let result = std::thread::spawn(move || {
        let mut lease = clone.try_acquire().unwrap();
        lease.as_mut().fill(255);
        panic!("intentional lease owner panic");
    })
    .join();
    assert!(result.is_err());
    let lease = pool.try_acquire().unwrap();
    assert_eq!(lease.as_ref(), &[0; 64]);
}

#[test]
fn last_partial_word_does_not_expose_padding_bits() {
    let bits = usize::BITS as usize;
    let pool = AlignedPool::new(Layout::from_size_align(9, 64).unwrap(), bits + 3).unwrap();
    let mut held: Vec<_> = (0..bits).map(|_| pool.try_acquire().unwrap()).collect();
    let active = Mutex::new(HashSet::new());
    let barrier = Barrier::new(3);
    std::thread::scope(|scope| {
        for worker in 0..3 {
            let pool = &pool;
            let active = &active;
            let barrier = &barrier;
            scope.spawn(move || {
                for _ in 0..32 {
                    barrier.wait();
                    let mut lease = pool.try_acquire().unwrap();
                    let address = lease.as_ref().as_ptr() as usize;
                    assert!(active.lock().unwrap().insert(address));
                    assert_eq!(lease.as_ref(), &[0; 9]);
                    lease.as_mut().fill(worker + 1);
                    barrier.wait();
                    assert_eq!(pool.try_acquire().unwrap_err(), PoolError::Exhausted);
                    assert_eq!(lease.as_ref(), &[worker + 1; 9]);
                    barrier.wait();
                    assert!(active.lock().unwrap().remove(&address));
                    drop(lease);
                }
            });
        }
    });
    held.extend((0..3).map(|_| pool.try_acquire().unwrap()));
    assert_eq!(pool.try_acquire().unwrap_err(), PoolError::Exhausted);
    drop(held);
    assert!(active.lock().unwrap().is_empty());
}

#[test]
fn hinted_scan_wraps_and_never_uses_invalid_bits() {
    let bits = usize::BITS as usize;
    let capacity = bits * 2 + 3;
    let pool = AlignedPool::new(Layout::from_size_align(1, 64).unwrap(), capacity).unwrap();
    let mut leases = Vec::new();
    let mut addresses = HashSet::new();
    for _ in 0..capacity {
        let lease = pool.try_acquire_near(bits * 2).unwrap();
        assert!(addresses.insert(lease.as_ref().as_ptr() as usize));
        leases.push(lease);
    }
    assert_eq!(
        pool.try_acquire_near(usize::MAX).unwrap_err(),
        PoolError::Exhausted
    );
    let lease = leases.swap_remove(capacity / 2);
    let pointer = lease.as_ref().as_ptr();
    drop(lease);
    let replacement = pool.try_acquire_near(usize::MAX).unwrap();
    assert_eq!(replacement.as_ref().as_ptr(), pointer);
    drop((replacement, leases));
    let empty = AlignedPool::new(pool.layout(), 0).unwrap();
    assert_eq!(
        empty.try_acquire_near(usize::MAX).unwrap_err(),
        PoolError::Exhausted
    );
}

#[test]
fn independent_word_hints_preserve_ownership_under_churn() {
    const WORKERS: usize = 4;
    let bits = usize::BITS as usize;
    let pool = AlignedPool::new(
        Layout::from_size_align(17, 64).unwrap(),
        WORKERS * bits,
    )
    .unwrap();
    let start = Barrier::new(WORKERS);
    let active = Mutex::new(HashSet::new());
    std::thread::scope(|scope| {
        for worker in 0..WORKERS {
            let pool = &pool;
            let start = &start;
            let active = &active;
            scope.spawn(move || {
                start.wait();
                for _ in 0..256 {
                    let mut lease = pool.try_acquire_near(worker * bits).unwrap();
                    let address = lease.as_ref().as_ptr() as usize;
                    assert!(active.lock().unwrap().insert(address));
                    assert_eq!(lease.as_ref(), &[0; 17]);
                    lease.as_mut().fill(worker as u8 + 1);
                    std::thread::yield_now();
                    assert_eq!(lease.as_ref(), &[worker as u8 + 1; 17]);
                    assert!(active.lock().unwrap().remove(&address));
                    drop(lease);
                }
            });
        }
    });
    let all: Vec<_> = (0..pool.capacity())
        .map(|_| pool.try_acquire().unwrap())
        .collect();
    assert_eq!(pool.try_acquire().unwrap_err(), PoolError::Exhausted);
    drop(all);
    assert!(active.lock().unwrap().is_empty());
}
