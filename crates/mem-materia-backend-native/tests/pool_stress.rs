use std::{alloc::Layout, thread};

use mem_materia_backend_native::{AlignedPool, PoolError};

#[test]
fn mixed_lease_lifetimes_reclaim_all_capacity_after_parallel_churn() {
    let workers = if cfg!(miri) { 4 } else { 8 };
    let rounds = if cfg!(miri) { 16 } else { 2048 };
    let bits = usize::BITS as usize;
    let pool = AlignedPool::new(Layout::from_size_align(129, 64).unwrap(), bits * workers).unwrap();
    thread::scope(|scope| {
        for worker in 0..workers {
            let pool = &pool;
            scope.spawn(move || {
                let hint = worker * bits;
                for round in 0..rounds {
                    let value = (worker * 17 + round) as u8;
                    let mut retained = pool.try_borrow_near(hint).unwrap().into_owned();
                    assert!(retained.as_ref().iter().all(|&byte| byte == 0));
                    retained.as_mut().fill(value);
                    let mut batch = pool.try_borrow_batch_near(hint, 8).unwrap();
                    let mut independent = batch.next().unwrap();
                    assert!(independent.as_ref().iter().all(|&byte| byte == 0));
                    independent.as_mut().fill(value.wrapping_add(1));
                    let mut group = batch.into_group();
                    assert_eq!(group.len(), 7);
                    for chunk in group.chunks_mut() {
                        assert!(chunk.iter().all(|&byte| byte == 0));
                        chunk.fill(value.wrapping_add(2));
                    }
                    if round % 7 == 0 {
                        thread::yield_now();
                    }
                    assert!(retained.as_ref().iter().all(|&byte| byte == value));
                    assert!(
                        independent
                            .as_ref()
                            .iter()
                            .all(|&byte| byte == value.wrapping_add(1))
                    );
                    assert!(
                        group.chunks().all(|chunk| {
                            chunk.iter().all(|&byte| byte == value.wrapping_add(2))
                        })
                    );
                    drop(group);
                    drop(independent);
                    drop(retained);
                }
            });
        }
    });
    let all: Vec<_> = (0..pool.capacity())
        .map(|_| pool.try_borrow().unwrap())
        .collect();
    assert!(all.iter().all(|lease| lease.as_ref() == [0; 129]));
    assert_eq!(pool.try_borrow().unwrap_err(), PoolError::Exhausted);
    drop(all);
    assert!(pool.try_borrow().is_ok());
}
