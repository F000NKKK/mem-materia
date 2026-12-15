use std::{
    alloc::Layout,
    collections::HashSet,
    sync::{Barrier, Mutex},
};

use mem_materia_backend_native::{AlignedPool, PoolError};

#[test]
fn group_chunks_are_disjoint_aligned_and_reusable() {
    let bits = usize::BITS as usize;
    for capacity in [0, 1, 7, bits - 1, bits, bits + 3] {
        for size in [0, 1, 17, 512] {
            for align in [1, 64, 4096] {
                let pool =
                    AlignedPool::new(Layout::from_size_align(size, align).unwrap(), capacity)
                        .unwrap();
                let mut empty = pool.try_borrow_group(0).unwrap();
                assert!(empty.is_empty());
                assert_eq!(empty.chunks_mut().count(), 0);
                if capacity == 0 {
                    assert_eq!(pool.try_borrow_group(1).unwrap_err(), PoolError::Exhausted);
                    continue;
                }
                let mut group = pool.try_borrow_group(usize::MAX).unwrap();
                let count = capacity.min(bits);
                assert_eq!(group.len(), count);
                let mut addresses = HashSet::new();
                // Keep all mutable slices live simultaneously.
                let chunks: Vec<_> = group.chunks_mut().collect();
                for (i, chunk) in chunks.into_iter().enumerate() {
                    assert_eq!(chunk.len(), size);
                    assert_eq!(chunk.as_ptr().addr() % align, 0);
                    if size != 0 {
                        assert!(addresses.insert(chunk.as_ptr().addr()));
                    }
                    assert!(chunk.iter().all(|&b| b == 0));
                    chunk.fill(i as u8 + 1);
                }
                for (i, chunk) in group.chunks().enumerate() {
                    assert!(chunk.iter().all(|&b| b == i as u8 + 1));
                }
                let others: Vec<_> = (count..capacity)
                    .map(|_| pool.try_borrow().unwrap())
                    .collect();
                assert_eq!(pool.try_borrow().unwrap_err(), PoolError::Exhausted);
                drop(group);
                let group = pool.try_borrow_group(count).unwrap();
                assert_eq!(group.len(), count);
                for chunk in group.chunks() {
                    assert!(chunk.iter().all(|&b| b == 0));
                }
                drop((group, others));
            }
        }
    }
}

#[test]
fn conversion_keeps_yielded_leases_independent_and_handles_fragmentation() {
    let bits = usize::BITS as usize;
    let pool = AlignedPool::new(Layout::from_size_align(33, 64).unwrap(), bits + 3).unwrap();
    let mut held: Vec<_> = (0..pool.capacity())
        .map(|_| Some(pool.try_borrow().unwrap()))
        .collect();
    let holes = [1, 4, bits - 1];
    let mut addresses = HashSet::new();
    for index in holes {
        let lease = held[index].take().unwrap();
        addresses.insert(lease.as_ref().as_ptr().addr());
    }
    let mut batch = pool.try_borrow_batch_near(bits, 9).unwrap();
    let mut independent = batch.next().unwrap();
    independent.as_mut().fill(42);
    assert!(addresses.remove(&independent.as_ref().as_ptr().addr()));
    let mut group = batch.into_group();
    assert_eq!(group.len(), 2);
    for chunk in group.chunks_mut() {
        assert!(addresses.remove(&chunk.as_ptr().addr()));
        chunk.fill(19);
    }
    assert!(addresses.is_empty());
    assert_eq!(pool.try_borrow().unwrap_err(), PoolError::Exhausted);
    drop(group);
    let restored = pool.try_borrow_group(9).unwrap();
    assert_eq!(restored.len(), 2);
    assert_eq!(independent.as_ref(), &[42; 33]);
    drop((restored, independent, held));
}

#[test]
fn group_releases_on_unwind_in_another_scoped_thread() {
    let pool = AlignedPool::new(Layout::from_size_align(64, 64).unwrap(), 8).unwrap();
    let mut group = pool.try_borrow_group(8).unwrap();
    std::thread::scope(|scope| {
        let result = scope
            .spawn(move || {
                for chunk in group.chunks_mut() {
                    chunk.fill(255);
                }
                panic!("intentional group unwind");
            })
            .join();
        assert!(result.is_err());
    });
    let group = pool.try_borrow_group(8).unwrap();
    assert_eq!(group.len(), 8);
    assert!(group.chunks().all(|chunk| chunk == [0; 64]));
}

#[test]
fn concurrent_groups_and_independent_leases_do_not_overlap() {
    const WORKERS: usize = 4;
    let bits = usize::BITS as usize;
    let pool = AlignedPool::new(Layout::from_size_align(17, 64).unwrap(), bits * WORKERS).unwrap();
    let active = Mutex::new(HashSet::new());
    let barrier = Barrier::new(WORKERS);
    std::thread::scope(|scope| {
        for worker in 0..WORKERS {
            let (pool, active, barrier) = (&pool, &active, &barrier);
            scope.spawn(move || {
                for round in 0..128 {
                    barrier.wait();
                    let mut group = pool.try_borrow_group_near(worker * bits, 8).unwrap();
                    assert_eq!(group.len(), 8);
                    let single = pool.try_borrow_near(worker * bits).unwrap();
                    let value = (worker + round) as u8;
                    {
                        let mut active = active.lock().unwrap();
                        assert!(active.insert(single.as_ref().as_ptr().addr()));
                        for chunk in group.chunks_mut() {
                            assert!(active.insert(chunk.as_ptr().addr()));
                            assert_eq!(chunk, &[0; 17]);
                            chunk.fill(value);
                        }
                    }
                    barrier.wait();
                    {
                        let mut active = active.lock().unwrap();
                        assert!(active.remove(&single.as_ref().as_ptr().addr()));
                        for chunk in group.chunks() {
                            assert_eq!(chunk, &[value; 17]);
                            assert!(active.remove(&chunk.as_ptr().addr()));
                        }
                    }
                    drop((group, single));
                    barrier.wait();
                }
            });
        }
    });
    assert!(active.lock().unwrap().is_empty());
    let held: Vec<_> = (0..pool.capacity())
        .map(|_| pool.try_borrow().unwrap())
        .collect();
    assert_eq!(pool.try_borrow_group(1).unwrap_err(), PoolError::Exhausted);
    drop(held);
}

#[test]
fn bulk_initialization_preserves_live_neighbors_for_every_mask() {
    for size in [1, 17, 64, 129] {
        let pool = AlignedPool::new(Layout::from_size_align(size, 64).unwrap(), 8).unwrap();
        for mask in 1..256_usize {
            let mut held: Vec<_> = (0..8)
                .map(|index| {
                    let mut lease = pool.try_borrow().unwrap();
                    lease.as_mut().fill(index as u8 + 1);
                    Some(lease)
                })
                .collect();
            for (index, lease) in held.iter_mut().enumerate() {
                if mask & (1 << index) != 0 {
                    drop(lease.take());
                }
            }
            let mut group = pool.try_borrow_group(8).unwrap();
            assert_eq!(group.len(), mask.count_ones() as usize);
            for chunk in group.chunks_mut() {
                assert!(chunk.iter().all(|&byte| byte == 0));
                chunk.fill(255);
            }
            for (index, lease) in held.iter().enumerate() {
                if let Some(lease) = lease {
                    assert!(lease.as_ref().iter().all(|&byte| byte == index as u8 + 1));
                }
            }
            drop((group, held));
        }
    }
}
