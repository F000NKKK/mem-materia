use std::{
    alloc::Layout,
    collections::HashSet,
    sync::{Barrier, Mutex},
};

use mem_materia_backend_native::{AlignedPool, PoolError};

#[test]
fn batch_limits_and_partial_word_boundaries() {
    let bits = usize::BITS as usize;
    for capacity in [0, 1, bits - 1, bits, bits + 3, 2 * bits + 1] {
        let pool = AlignedPool::new(Layout::from_size_align(17, 64).unwrap(), capacity).unwrap();
        for limit in [0, 1, 3, bits - 1, bits, usize::MAX] {
            let result = pool.try_borrow_batch(limit);
            if capacity == 0 && limit != 0 {
                assert_eq!(result.unwrap_err(), PoolError::Exhausted);
                continue;
            }
            let mut batch = result.unwrap();
            let expected = capacity.min(bits).min(limit);
            assert_eq!(batch.len(), expected);
            let mut held = Vec::new();
            for remaining in (0..expected).rev() {
                let lease = batch.next().unwrap();
                assert_eq!(lease.as_ref(), &[0; 17]);
                assert_eq!(batch.len(), remaining);
                held.push(lease);
            }
            assert!(batch.next().is_none());
            assert!(batch.next().is_none());
            drop(batch);
            let others: Vec<_> = (expected..capacity)
                .map(|_| pool.try_borrow().unwrap())
                .collect();
            assert_eq!(pool.try_borrow().unwrap_err(), PoolError::Exhausted);
            drop((held, others));
        }
    }
}

#[test]
fn dropping_partial_batch_releases_only_unconsumed_bits() {
    let pool = AlignedPool::new(Layout::from_size_align(33, 64).unwrap(), 8).unwrap();
    let mut batch = pool.try_borrow_batch(8).unwrap();
    let mut first = batch.next().unwrap();
    first.as_mut().fill(42);
    let address = first.as_ref().as_ptr();
    let second = batch.next().unwrap().into_owned();
    assert_eq!(pool.try_borrow().unwrap_err(), PoolError::Exhausted);
    drop(batch);
    let others: Vec<_> = (0..6).map(|_| pool.try_borrow().unwrap()).collect();
    assert_eq!(pool.try_borrow().unwrap_err(), PoolError::Exhausted);
    assert_eq!(first.as_ref(), &[42; 33]);
    drop(first);
    let replacement = pool.try_borrow().unwrap();
    assert_eq!(replacement.as_ref().as_ptr(), address);
    assert_eq!(replacement.as_ref(), &[0; 33]);
    drop((second, replacement, others));
}

#[test]
fn fragmented_word_and_hint_wrap_preserve_all_slots() {
    let bits = usize::BITS as usize;
    let pool = AlignedPool::new(Layout::from_size_align(9, 64).unwrap(), bits + 3).unwrap();
    let mut held: Vec<_> = (0..pool.capacity())
        .map(|_| Some(pool.try_borrow().unwrap()))
        .collect();
    let indices = [1, 3, bits - 1];
    let mut addresses = HashSet::new();
    for index in indices {
        let lease = held[index].take().unwrap();
        addresses.insert(lease.as_ref().as_ptr() as usize);
    }
    let batch = pool.try_borrow_batch_near(bits, usize::MAX).unwrap();
    assert_eq!(batch.len(), indices.len());
    let returned: Vec<_> = batch.collect();
    for lease in &returned {
        assert!(addresses.remove(&(lease.as_ref().as_ptr() as usize)));
    }
    assert!(addresses.is_empty());
    assert_eq!(pool.try_borrow().unwrap_err(), PoolError::Exhausted);
    drop((held, returned));
}

#[test]
fn partial_batch_unwind_reclaims_every_reservation() {
    let pool = AlignedPool::new(Layout::from_size_align(64, 64).unwrap(), 16).unwrap();
    let result = std::panic::catch_unwind(|| {
        let mut batch = pool.try_borrow_batch(16).unwrap();
        let mut first = batch.next().unwrap();
        first.as_mut().fill(123);
        let _owned = batch.next().unwrap().into_owned();
        panic!("intentional partial batch unwind");
    });
    assert!(result.is_err());
    let batch = pool.try_borrow_batch(16).unwrap();
    assert_eq!(batch.len(), 16);
    for lease in batch {
        assert_eq!(lease.as_ref(), &[0; 64]);
    }
}

#[test]
fn concurrent_batches_and_single_leases_never_overlap() {
    const WORKERS: usize = 4;
    let bits = usize::BITS as usize;
    let pool = AlignedPool::new(Layout::from_size_align(17, 64).unwrap(), WORKERS * bits).unwrap();
    let active = Mutex::new(HashSet::new());
    let barrier = Barrier::new(WORKERS);
    std::thread::scope(|scope| {
        for worker in 0..WORKERS {
            let (pool, active, barrier) = (&pool, &active, &barrier);
            scope.spawn(move || {
                for round in 0..128 {
                    barrier.wait();
                    let batch = pool.try_borrow_batch_near(worker * bits, 8).unwrap();
                    assert_eq!(batch.len(), 8);
                    let mut held: Vec<_> = batch.take(4).collect();
                    held.push(pool.try_borrow_near(worker * bits).unwrap());
                    for lease in &mut held {
                        assert!(
                            active
                                .lock()
                                .unwrap()
                                .insert(lease.as_ref().as_ptr() as usize)
                        );
                        assert_eq!(lease.as_ref(), &[0; 17]);
                        lease.as_mut().fill((worker + round) as u8);
                    }
                    barrier.wait();
                    for lease in &held {
                        assert_eq!(lease.as_ref(), &[(worker + round) as u8; 17]);
                        assert!(
                            active
                                .lock()
                                .unwrap()
                                .remove(&(lease.as_ref().as_ptr() as usize))
                        );
                    }
                    drop(held);
                    barrier.wait();
                }
            });
        }
    });
    assert!(active.lock().unwrap().is_empty());
    let all: Vec<_> = (0..pool.capacity())
        .map(|_| pool.try_borrow().unwrap())
        .collect();
    assert_eq!(pool.try_borrow().unwrap_err(), PoolError::Exhausted);
    drop(all);
}

#[test]
fn zero_size_batches_keep_distinct_logical_credits() {
    let pool = AlignedPool::new(Layout::from_size_align(0, 4096).unwrap(), 7).unwrap();
    let batch = pool.try_borrow_batch(usize::MAX).unwrap();
    assert_eq!(batch.len(), 7);
    let leases: Vec<_> = batch.collect();
    for lease in &leases {
        assert!(lease.as_ref().is_empty());
        assert_eq!(lease.as_ref().as_ptr().addr() % 4096, 0);
    }
    assert_eq!(pool.try_borrow().unwrap_err(), PoolError::Exhausted);
    drop(leases);
    assert_eq!(pool.try_borrow_batch(7).unwrap().len(), 7);
}
