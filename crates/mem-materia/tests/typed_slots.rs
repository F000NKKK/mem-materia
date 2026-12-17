use mem_materia::{GenerationKey, GenerationalPool, GenerationalSlab, Slab};

#[test]
fn portable_facade_provides_the_canonical_slot_types() {
    let mut unversioned = Slab::new();
    let index = unversioned.insert("old");
    assert_eq!(unversioned.remove(index), Some("old"));
    assert_eq!(unversioned.insert("replacement"), index);

    let mut slab = GenerationalSlab::new();
    let stale: mem_materia_core::GenerationKey = slab.try_insert(1).unwrap();
    assert_eq!(slab.remove(stale), Some(1));
    let (fresh, entry): (GenerationKey, &mut i32) = slab.try_insert_entry(2).unwrap();
    *entry += 3;
    assert_eq!(fresh.index(), stale.index());
    assert_eq!(slab.get(stale), None);
    assert_eq!(slab.into_values().collect::<Vec<_>>(), [5]);

    let mut fixed = GenerationalPool::try_new(1).unwrap();
    let old = fixed.try_insert(7).unwrap();
    assert_eq!(fixed.try_insert(8), Err(8));
    assert_eq!(fixed.remove(old), Some(7));
    let current = fixed.try_insert(9).unwrap();
    assert_eq!(fixed.get(old), None);
    assert!(fixed.contains(current));
    assert_eq!(fixed.into_values().collect::<Vec<_>>(), [9]);
}

#[cfg(all(feature = "native", target_has_atomic = "64"))]
#[test]
fn native_feature_exposes_the_packed_atomic_pool() {
    use core::num::NonZeroU32;

    use mem_materia::native::{AtomicGenerationalPool, AtomicSlotKey};

    let pool = AtomicGenerationalPool::try_new(1).unwrap();
    let old: AtomicSlotKey = pool.try_insert_from(0, NonZeroU32::MIN).unwrap();
    assert_eq!(
        pool.try_insert_from(0, NonZeroU32::MAX),
        Err(NonZeroU32::MAX)
    );
    assert_eq!(pool.remove(old), Some(NonZeroU32::MIN));
    let current = pool.try_insert_from(0, NonZeroU32::MAX).unwrap();
    assert_eq!(pool.get(old), None);
    assert_eq!(pool.remove(current), Some(NonZeroU32::MAX));
}

#[cfg(all(feature = "native", target_has_atomic = "64"))]
#[test]
fn two_atomic_workers_reuse_slots_without_reviving_stale_keys() {
    use core::num::NonZeroU32;
    use std::{sync::Barrier, thread};

    use mem_materia::native::AtomicGenerationalPool;

    let pool = AtomicGenerationalPool::try_new(2).unwrap();
    let start = Barrier::new(2);
    thread::scope(|scope| {
        for value in [NonZeroU32::MIN, NonZeroU32::MAX] {
            let (pool, start) = (&pool, &start);
            scope.spawn(move || {
                start.wait();
                for _ in 0..32 {
                    let key = (0..256)
                        .find_map(|_| match pool.try_insert_from(0, value) {
                            Ok(key) => Some(key),
                            Err(returned) => {
                                assert_eq!(returned, value);
                                thread::yield_now();
                                None
                            }
                        })
                        .expect("one free slot per worker");
                    assert_eq!(pool.get(key), Some(value));
                    assert_eq!(pool.remove(key), Some(value));
                    assert_eq!(pool.remove(key), None);
                }
            });
        }
    });
    let first = pool.try_claim(0, NonZeroU32::MIN).unwrap();
    let second = pool.try_claim(1, NonZeroU32::MAX).unwrap();
    assert_eq!(pool.remove(first), Some(NonZeroU32::MIN));
    assert_eq!(pool.remove(second), Some(NonZeroU32::MAX));
}

#[cfg(feature = "sharded-pool")]
#[test]
fn sharded_pool_feature_exposes_cross_thread_typed_admission() {
    use mem_materia::native::{ShardedGenerationalPool, ShardedKey};

    let pool = ShardedGenerationalPool::try_new(2, 2).unwrap();
    let old: ShardedKey = pool.try_insert_from(1, ["one", "two"]).unwrap();
    let other = pool.try_insert_from(0, ["three", "four"]).unwrap();
    let value =
        std::thread::scope(|scope| scope.spawn(|| pool.remove(old)).join().unwrap().unwrap());
    let current = pool.try_insert_from(1, value).unwrap();
    assert_ne!(old, current);
    assert_eq!(pool.try_remove(old), Ok(None));
    assert_eq!(pool.remove(current), Some(["one", "two"]));
    assert_eq!(pool.remove(other), Some(["three", "four"]));
}

#[cfg(feature = "sharded-pool")]
#[test]
fn consuming_typed_pool_moves_non_sync_values_and_drops_unread_entries() {
    use std::{
        cell::Cell,
        sync::atomic::{AtomicUsize, Ordering},
        thread,
    };

    use mem_materia::native::ShardedGenerationalPool;

    #[derive(Debug)]
    struct Owned<'a> {
        value: Box<Cell<usize>>,
        dropped: &'a AtomicUsize,
    }

    impl Drop for Owned<'_> {
        fn drop(&mut self) {
            self.dropped.fetch_add(1, Ordering::Relaxed);
        }
    }

    let drops = [
        AtomicUsize::new(0),
        AtomicUsize::new(0),
        AtomicUsize::new(0),
    ];
    let pool = ShardedGenerationalPool::try_new(3, 3).unwrap();
    let value = Box::new(Cell::new(0));
    let address = std::ptr::from_ref(value.as_ref());
    pool.try_insert_from(
        0,
        Owned {
            value,
            dropped: &drops[0],
        },
    )
    .unwrap();
    thread::scope(|scope| {
        scope
            .spawn(|| {
                for (index, dropped) in drops.iter().enumerate().skip(1) {
                    pool.try_insert_from(
                        index,
                        Owned {
                            value: Box::new(Cell::new(index)),
                            dropped,
                        },
                    )
                    .unwrap();
                }
            })
            .join()
            .unwrap();
    });

    let mut values = pool.into_values();
    let first = values.next().unwrap();
    assert_eq!(std::ptr::from_ref(first.value.as_ref()), address);
    assert_eq!(first.value.get(), 0);
    drop(values);
    assert_eq!(
        drops.each_ref().map(|n| n.load(Ordering::Relaxed)),
        [0, 1, 1]
    );
    drop(first);
    assert_eq!(drops.map(|n| n.load(Ordering::Relaxed)), [1, 1, 1]);
}

#[cfg(all(feature = "native", target_has_atomic = "64"))]
#[test]
fn native_atomic_typed_pool_preserves_ownership_across_borrowing_and_removal() {
    use mem_materia::native::{AtomicTypedPool, SlotBusy};

    let pool = AtomicTypedPool::try_new(1).unwrap();
    let mut source = String::with_capacity(16);
    source.push_str("old");
    let address = source.as_ptr();
    let key = pool.try_insert_from(0, source).unwrap();
    let read = pool.try_read(key).unwrap().unwrap();
    let removal = pool.try_reserve_removal(key).unwrap().unwrap();
    assert!(matches!(pool.try_read(key), Err(SlotBusy)));
    assert_eq!(read.as_ptr(), address);
    assert_eq!(
        pool.try_with_mut(key, |_| unreachable!()),
        Err::<Option<()>, _>(SlotBusy)
    );
    drop(removal);
    drop(read);
    assert_eq!(pool.try_with_mut(key, |s| s.push('!')), Ok(Some(())));
    let owned = pool.try_remove(key).unwrap().unwrap();
    assert_eq!(owned, "old!");
    assert_eq!(owned.as_ptr(), address);
    let next = pool.try_insert_from(0, owned).unwrap();
    assert_ne!(next, key);
    assert!(pool.try_read(key).unwrap().is_none());
}
