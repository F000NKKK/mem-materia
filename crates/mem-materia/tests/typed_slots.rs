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
    assert_eq!(fixed.remove(current), Some(9));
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

#[cfg(feature = "aligned-pool")]
#[test]
fn aligned_pool_feature_exposes_cross_thread_typed_admission() {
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
