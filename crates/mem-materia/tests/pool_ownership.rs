#![cfg(feature = "native")]

use core::alloc::Layout;
use mem_materia::{
    BufferChain, Segment,
    native::{AlignedPool, PoolError},
};

#[test]
fn split_views_keep_pool_credit_until_last_owner_drops() {
    let pool = AlignedPool::new(Layout::from_size_align(64, 64).unwrap(), 1).unwrap();
    let mut lease = pool.try_acquire().unwrap();
    let pointer = lease.as_ref().as_ptr();
    lease.as_mut().fill(42);
    let mut chain = BufferChain::new(64, 4);
    chain.push(Segment::new(lease)).unwrap();
    let prefix = chain.take_prefix(17).unwrap();
    assert_eq!(prefix.chunks().next().unwrap().as_ptr(), pointer);
    assert_eq!(
        chain.chunks().next().unwrap().as_ptr(),
        pointer.wrapping_add(17)
    );
    assert_eq!(pool.try_acquire().unwrap_err(), PoolError::Exhausted);
    drop(chain);
    assert_eq!(pool.try_acquire().unwrap_err(), PoolError::Exhausted);
    std::thread::spawn(move || drop(prefix)).join().unwrap();
    let lease = pool.try_acquire().unwrap();
    assert_eq!(lease.as_ref().as_ptr(), pointer);
    assert_eq!(lease.as_ref(), &[0; 64]);
}
