//! Bounded, generation-checked typed slots with nonblocking read leases.

use alloc::vec::Vec;
use core::{
    cell::UnsafeCell,
    mem::MaybeUninit,
    ops::Deref,
    sync::atomic::{AtomicU64, Ordering},
};

use mem_materia_core::PoolError;

const WRITING: u64 = 1 << 31;
const LIVE: u64 = 1 << 30;
const DRAINING: u64 = 1 << 29;
const READERS: u64 = DRAINING - 1;
const FLAGS: u64 = u32::MAX as u64;

struct WriteRelease<'a>(&'a AtomicU64);

impl Drop for WriteRelease<'_> {
    fn drop(&mut self) {
        self.0.fetch_and(!WRITING, Ordering::Release);
    }
}

struct Slot<T> {
    state: AtomicU64,
    value: UnsafeCell<MaybeUninit<T>>,
}

// SAFETY: transitions to WRITING grant exclusive access. LIVE publishes an
// initialized T; every reference owns a reader count that blocks removal.
unsafe impl<T: Send + Sync> Sync for Slot<T> {}

impl<T> Slot<T> {
    /// Caller must own the transition from initialized LIVE to WRITING with
    /// zero readers. WRITING excludes all other access to the payload.
    unsafe fn take_and_release(&self, generation: u64) -> T {
        // SAFETY: the caller holds exclusive access to an initialized value.
        let value = unsafe { (*self.value.get()).assume_init_read() };
        self.state.store(generation, Ordering::Release);
        value
    }
}

impl<T> Drop for Slot<T> {
    fn drop(&mut self) {
        if *self.state.get_mut() & LIVE != 0 {
            // SAFETY: LIVE means initialized; exclusive access excludes leases.
            unsafe { self.value.get_mut().assume_init_drop() };
        }
    }
}

/// A key scoped to one atomic typed pool.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub struct AtomicTypedKey {
    index: usize,
    generation: u32,
}

/// A transient state change or active read lease prevents this operation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SlotBusy;

/// A nonblocking shared lease preventing removal or reuse of its slot.
///
/// A reference borrowed through the lease cannot outlive it:
///
/// ```compile_fail,E0597
/// use mem_materia_backend_native::AtomicTypedPool;
/// let pool = AtomicTypedPool::try_new(1).unwrap();
/// let key = pool.try_insert_from(0, String::from("first")).unwrap();
/// let value = {
///     let lease = pool.try_read(key).unwrap().unwrap();
///     lease.as_str()
/// };
/// assert_eq!(value, "first");
/// ```
pub struct AtomicReadLease<'a, T>(&'a Slot<T>);

impl<T> Deref for AtomicReadLease<'_, T> {
    type Target = T;

    fn deref(&self) -> &T {
        // SAFETY: acquiring a reader count observes the initialized value and
        // blocks the transition to exclusive removal until the lease drops.
        unsafe { (*self.0.value.get()).assume_init_ref() }
    }
}

impl<T> Drop for AtomicReadLease<'_, T> {
    fn drop(&mut self) {
        self.0.state.fetch_sub(1, Ordering::Release);
    }
}

/// A removal reservation that excludes new readers but leaves existing leases valid.
///
/// Dropping it without taking the value reopens the slot to readers. Forgetting
/// it keeps the slot reserved until the pool is destroyed.
#[must_use = "dropping this reservation reopens the slot to readers"]
pub struct AtomicRemoveReservation<'pool, T> {
    slot: &'pool Slot<T>,
    generation: u64,
    armed: bool,
}

impl<T> AtomicRemoveReservation<'_, T> {
    /// Moves out the value if all readers have left; otherwise returns the
    /// reservation so the caller may try again or drop it to cancel.
    pub fn try_take(mut self) -> Result<T, Self> {
        let expected = self.generation | LIVE | DRAINING;
        if self
            .slot
            .state
            .compare_exchange(
                expected,
                self.generation | WRITING,
                Ordering::AcqRel,
                Ordering::Relaxed,
            )
            .is_err()
        {
            return Err(self);
        }
        // The vacant state can immediately be acquired under a new generation
        // after publication, so this reservation must not clear its bit later.
        self.armed = false;
        // SAFETY: the CAS grants exclusive access only with zero readers.
        Ok(unsafe { self.slot.take_and_release(self.generation) })
    }
}

impl<T> Drop for AtomicRemoveReservation<'_, T> {
    fn drop(&mut self) {
        if self.armed {
            // While DRAINING is set, no other remover or inserter can change
            // this generation; existing leases may only decrement READERS.
            self.slot.state.fetch_and(!DRAINING, Ordering::Release);
        }
    }
}

/// Preallocated atomic storage for owned values and guarded reads.
///
/// Admission makes at most one compare-and-exchange attempt per eligible
/// slot. An occupied slot cannot be removed while it has a read lease or
/// a scoped mutable borrow.
///
/// This pool requires a target with 64-bit atomics. Shared access across
/// threads requires `T: Send + Sync`. A busy operation reports contention
/// instead of blocking; plain removal does not reserve a place in line.
///
/// ```
/// use mem_materia_backend_native::{AtomicTypedPool, SlotBusy};
///
/// let pool = AtomicTypedPool::try_new(1).unwrap();
/// let key = pool.try_insert_from(0, String::from("first")).unwrap();
/// let lease = pool.try_read(key).unwrap().unwrap();
/// assert_eq!(&*lease, "first");
/// assert_eq!(pool.try_remove(key), Err(SlotBusy));
/// drop(lease);
/// assert_eq!(pool.try_with_mut(key, |value| value.push('!')), Ok(Some(())));
/// assert_eq!(pool.try_remove(key), Ok(Some(String::from("first!"))));
/// ```
pub struct AtomicTypedPool<T> {
    slots: Vec<Slot<T>>,
}

impl<T> AtomicTypedPool<T> {
    /// Allocates all slots up front.
    pub fn try_new(capacity: usize) -> Result<Self, PoolError> {
        let mut slots = Vec::new();
        slots
            .try_reserve_exact(capacity)
            .map_err(|_| PoolError::Allocation)?;
        slots.resize_with(capacity, || Slot {
            state: AtomicU64::new(0),
            value: UnsafeCell::new(MaybeUninit::uninit()),
        });
        Ok(Self { slots })
    }

    /// Returns the original capacity, including any retired slots.
    pub fn capacity(&self) -> usize {
        self.slots.len()
    }

    /// Attempts insertion from the hint, returning the original value on failure.
    pub fn try_insert_from(&self, hint: usize, value: T) -> Result<AtomicTypedKey, T> {
        let count = self.slots.len();
        if count == 0 {
            return Err(value);
        }
        let start = hint % count;
        for index in (start..count).chain(0..start) {
            let slot = &self.slots[index];
            let old = slot.state.load(Ordering::Relaxed);
            if old & FLAGS != 0 {
                continue;
            }
            let Some(generation) = ((old >> 32) as u32).checked_add(1) else {
                continue;
            };
            let next = u64::from(generation) << 32;
            if slot
                .state
                .compare_exchange(old, next | WRITING, Ordering::AcqRel, Ordering::Relaxed)
                .is_err()
            {
                continue;
            }
            // SAFETY: our transition from vacant to WRITING gives exclusive
            // access, acquiring the preceding removal before reinitializing.
            unsafe { (*slot.value.get()).write(value) };
            slot.state.store(next | LIVE, Ordering::Release);
            return Ok(AtomicTypedKey { index, generation });
        }
        Err(value)
    }

    /// Acquires a shared lease. Returns `Ok(None)` for a stale key.
    pub fn try_read(
        &self,
        key: AtomicTypedKey,
    ) -> Result<Option<AtomicReadLease<'_, T>>, SlotBusy> {
        let Some(slot) = self.slots.get(key.index) else {
            return Ok(None);
        };
        let old = slot.state.load(Ordering::Acquire);
        if (old >> 32) as u32 != key.generation || old & LIVE == 0 {
            return Ok(None);
        }
        if old & (DRAINING | WRITING) != 0 || old & READERS == READERS {
            return Err(SlotBusy);
        }
        slot.state
            .compare_exchange(old, old + 1, Ordering::Acquire, Ordering::Relaxed)
            .map_err(|_| SlotBusy)?;
        Ok(Some(AtomicReadLease(slot)))
    }

    /// Mutably borrows a live value for the duration of a callback.
    ///
    /// The callback is not invoked on a stale key or on contention. Reads and
    /// removal of this slot return `Err(SlotBusy)` while it runs, and may be
    /// retried after it returns. If the callback panics, the slot becomes
    /// accessible again; changes made before the panic are not rolled back.
    pub fn try_with_mut<R>(
        &self,
        key: AtomicTypedKey,
        f: impl FnOnce(&mut T) -> R,
    ) -> Result<Option<R>, SlotBusy> {
        let Some(slot) = self.slots.get(key.index) else {
            return Ok(None);
        };
        let old = slot.state.load(Ordering::Acquire);
        if (old >> 32) as u32 != key.generation || old & LIVE == 0 {
            return Ok(None);
        }
        if old & FLAGS != LIVE {
            return Err(SlotBusy);
        }
        slot.state
            .compare_exchange(old, old | WRITING, Ordering::AcqRel, Ordering::Relaxed)
            .map_err(|_| SlotBusy)?;
        let _release = WriteRelease(&slot.state);
        // SAFETY: exactly one caller can change LIVE with no readers into
        // LIVE|WRITING. Others refuse to create a reference or move the value
        // until WriteRelease publishes the callback's mutations.
        let value = unsafe { (*slot.value.get()).assume_init_mut() };
        Ok(Some(f(value)))
    }

    /// Claims the next removal of a live slot without waiting for its readers.
    ///
    /// New leases are refused once the reservation succeeds; existing leases
    /// continue to work. A conflicting operation can return `Err(SlotBusy)`;
    /// `Ok(None)` means the key no longer identifies a live slot.
    pub fn try_reserve_removal(
        &self,
        key: AtomicTypedKey,
    ) -> Result<Option<AtomicRemoveReservation<'_, T>>, SlotBusy> {
        let Some(slot) = self.slots.get(key.index) else {
            return Ok(None);
        };
        let old = slot.state.load(Ordering::Acquire);
        if (old >> 32) as u32 != key.generation || old & LIVE == 0 {
            return Ok(None);
        }
        if old & (DRAINING | WRITING) != 0 {
            return Err(SlotBusy);
        }
        slot.state
            .compare_exchange(old, old | DRAINING, Ordering::AcqRel, Ordering::Relaxed)
            .map_err(|_| SlotBusy)?;
        Ok(Some(AtomicRemoveReservation {
            slot,
            generation: old & !FLAGS,
            armed: true,
        }))
    }

    /// Moves a live value out; returns `Ok(None)` for a stale key.
    /// Existing leases or a race with another operation can return
    /// `Err(SlotBusy)`. The method never waits or invalidates a live lease.
    pub fn try_remove(&self, key: AtomicTypedKey) -> Result<Option<T>, SlotBusy> {
        let Some(slot) = self.slots.get(key.index) else {
            return Ok(None);
        };
        let old = slot.state.load(Ordering::Acquire);
        if (old >> 32) as u32 != key.generation || old & LIVE == 0 {
            return Ok(None);
        }
        if old & (DRAINING | WRITING | READERS) != 0 {
            return Err(SlotBusy);
        }
        let generation = old & !FLAGS;
        slot.state
            .compare_exchange(
                old,
                generation | WRITING,
                Ordering::AcqRel,
                Ordering::Relaxed,
            )
            .map_err(|_| SlotBusy)?;
        // SAFETY: the transition from initialized LIVE with zero readers
        // grants exclusive access and excludes all other removers.
        Ok(Some(unsafe { slot.take_and_release(generation) }))
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use std::{boxed::Box, sync::Barrier, thread};

    #[test]
    fn concurrent_leases_prevent_removal_until_both_drop() {
        let pool = AtomicTypedPool::try_new(1).unwrap();
        let key = pool.try_insert_from(0, Box::new(41)).unwrap();
        let first = pool.try_read(key).unwrap().unwrap();
        let barrier = Barrier::new(2);
        thread::scope(|scope| {
            scope.spawn(|| {
                let second = pool.try_read(key).unwrap().unwrap();
                barrier.wait();
                assert_eq!(**second, 41);
                barrier.wait();
            });
            barrier.wait();
            assert_eq!(pool.try_remove(key), Err(SlotBusy));
            assert_eq!(**first, 41);
            barrier.wait();
        });
        assert_eq!(pool.try_remove(key), Err(SlotBusy));
        drop(first);
        assert_eq!(pool.try_remove(key), Ok(Some(Box::new(41))));
        let next = pool.try_insert_from(0, Box::new(99)).unwrap();
        assert_ne!(key, next);
        assert!(pool.try_read(key).unwrap().is_none());
        assert_eq!(pool.try_remove(key), Ok(None));
        assert_eq!(pool.try_remove(next), Ok(Some(Box::new(99))));
    }

    #[test]
    fn reader_racing_slot_reuse_never_observes_another_generation() {
        use core::sync::atomic::{AtomicBool, AtomicU32};

        let pool = AtomicTypedPool::try_new(1).unwrap();
        let initial = pool.try_insert_from(0, Box::new([1u32; 16])).unwrap();
        let published = AtomicU32::new(initial.generation);
        let done = AtomicBool::new(false);
        let start = Barrier::new(3);
        struct Finish<'a>(&'a AtomicBool);
        impl Drop for Finish<'_> {
            fn drop(&mut self) {
                self.0.store(true, Ordering::Release);
            }
        }
        thread::scope(|scope| {
            let _finish = Finish(&done);
            for _ in 0..2 {
                scope.spawn(|| {
                    start.wait();
                    while !done.load(Ordering::Acquire) {
                        let generation = published.load(Ordering::Acquire);
                        let key = AtomicTypedKey {
                            index: 0,
                            generation,
                        };
                        if let Ok(Some(value)) = pool.try_read(key) {
                            thread::yield_now();
                            assert!(value.iter().all(|&x| x == generation));
                        }
                        thread::yield_now();
                    }
                });
            }
            start.wait();
            let mut active = initial;
            // Keep Miri's explored schedules small; native stress still runs 999 reuses.
            let end = if cfg!(miri) { 64 } else { 1_000 };
            for expected in 2..=end {
                loop {
                    match pool.try_remove(active) {
                        Ok(Some(value)) => {
                            assert_eq!(*value, [active.generation; 16]);
                            break;
                        }
                        Err(SlotBusy) => thread::yield_now(),
                        Ok(None) => panic!("writer lost the only live key"),
                    }
                }
                active = pool.try_insert_from(0, Box::new([expected; 16])).unwrap();
                assert_eq!(expected, active.generation);
                assert!(pool.try_read(initial).unwrap().is_none());
                published.store(active.generation, Ordering::Release);
                thread::yield_now();
            }
        });
    }

    #[test]
    fn two_removers_move_one_value_exactly_once() {
        let pool = AtomicTypedPool::try_new(1).unwrap();
        let key = pool.try_insert_from(0, Box::new([41u64; 8])).unwrap();
        let barrier = Barrier::new(2);
        let (first, second) = thread::scope(|scope| {
            let a = scope.spawn(|| {
                barrier.wait();
                pool.try_remove(key)
            });
            let b = scope.spawn(|| {
                barrier.wait();
                pool.try_remove(key)
            });
            (a.join().unwrap(), b.join().unwrap())
        });
        let mut removed = [first, second].into_iter().filter_map(|r| r.ok().flatten());
        assert_eq!(removed.next().as_deref(), Some(&[41; 8]));
        assert!(removed.next().is_none());
        let next = pool.try_insert_from(0, Box::new([42; 8])).unwrap();
        assert_eq!(pool.try_remove(key), Ok(None));
        assert_eq!(pool.try_remove(next).unwrap().as_deref(), Some(&[42; 8]));
    }

    #[test]
    fn lease_can_be_released_by_a_different_thread() {
        let pool = AtomicTypedPool::try_new(1).unwrap();
        let key = pool.try_insert_from(0, Box::new([17u32; 4])).unwrap();
        let lease = pool.try_read(key).unwrap().unwrap();
        assert_eq!(pool.try_remove(key), Err(SlotBusy));
        thread::scope(|scope| {
            scope
                .spawn(move || assert_eq!(**lease, [17; 4]))
                .join()
                .unwrap();
        });
        assert_eq!(pool.try_remove(key).unwrap().as_deref(), Some(&[17; 4]));
    }

    #[test]
    fn reservation_refuses_new_readers_and_removers_until_old_lease_exits() {
        let pool = AtomicTypedPool::try_new(1).unwrap();
        let key = pool.try_insert_from(0, Box::new(42)).unwrap();
        let current = pool.try_read(key).unwrap().unwrap();
        let intent = pool.try_reserve_removal(key).unwrap().unwrap();
        let intent = intent
            .try_take()
            .expect_err("old lease still protects the value");
        thread::scope(|scope| {
            scope
                .spawn(|| {
                    assert!(matches!(pool.try_read(key), Err(SlotBusy)));
                    assert!(matches!(pool.try_reserve_removal(key), Err(SlotBusy)));
                    assert_eq!(pool.try_remove(key), Err(SlotBusy));
                    assert_eq!(pool.try_insert_from(0, Box::new(0)), Err(Box::new(0)));
                })
                .join()
                .unwrap();
        });
        assert_eq!(**current, 42);
        drop(current);
        assert_eq!(intent.try_take().ok().as_deref(), Some(&42));
        let next = pool.try_insert_from(0, Box::new(75)).unwrap();
        assert_ne!(key, next);
        assert!(pool.try_reserve_removal(key).unwrap().is_none());
        assert_eq!(pool.try_remove(next).unwrap().as_deref(), Some(&75));
    }

    #[test]
    fn dropping_reservation_reopens_slot_without_invalidating_leases() {
        let pool = AtomicTypedPool::try_new(1).unwrap();
        let key = pool.try_insert_from(0, Box::new(41)).unwrap();
        let lease = pool.try_read(key).unwrap().unwrap();
        let intent = pool.try_reserve_removal(key).unwrap().unwrap();
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
            let _reservation = intent;
            panic!("cancel removal by unwinding");
        }));
        assert!(result.is_err());
        assert_eq!(**lease, 41);
        assert_eq!(**pool.try_read(key).unwrap().unwrap(), 41);
        assert_eq!(pool.try_remove(key), Err(SlotBusy));
        drop(lease);
        assert_eq!(pool.try_remove(key).unwrap().as_deref(), Some(&41));
    }

    #[test]
    fn mutable_callback_excludes_other_operations_and_publishes_changes() {
        let pool = AtomicTypedPool::try_new(1).unwrap();
        let key = pool.try_insert_from(0, Box::new([41u32; 4])).unwrap();
        let lease = pool.try_read(key).unwrap().unwrap();
        assert_eq!(
            pool.try_with_mut(key, |_| panic!("busy callback")),
            Err::<Option<()>, _>(SlotBusy)
        );
        drop(lease);
        let scope_barrier = Barrier::new(2);
        thread::scope(|scope| {
            let writer = scope.spawn(|| {
                pool.try_with_mut(key, |value| {
                    value[1] = 90;
                    scope_barrier.wait();
                    scope_barrier.wait();
                    value[2] = 91;
                })
            });
            scope_barrier.wait();
            // Always release the worker before asserting, even on a regression.
            let read = pool.try_read(key);
            let take = pool.try_remove(key);
            let reserve = pool.try_reserve_removal(key);
            let change = pool.try_with_mut(key, |_| ());
            scope_barrier.wait();
            assert!(matches!(read, Err(SlotBusy)));
            assert_eq!(take, Err(SlotBusy));
            assert!(matches!(reserve, Err(SlotBusy)));
            assert_eq!(change, Err::<Option<()>, _>(SlotBusy));
            assert_eq!(writer.join().unwrap(), Ok(Some(())));
        });
        assert_eq!(**pool.try_read(key).unwrap().unwrap(), [41, 90, 91, 41]);
        assert_eq!(
            pool.try_remove(key).unwrap().as_deref(),
            Some(&[41, 90, 91, 41])
        );
        assert_eq!(
            pool.try_with_mut(key, |_| panic!("stale callback")),
            Ok::<Option<()>, _>(None)
        );
    }

    #[test]
    fn mutable_callback_panic_releases_exclusive_access() {
        let pool = AtomicTypedPool::try_new(1).unwrap();
        let key = pool.try_insert_from(0, Box::new(6)).unwrap();
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            pool.try_with_mut(key, |value| {
                **value = 7;
                panic!("worker interrupted");
            })
        }));
        assert!(result.is_err());
        assert_eq!(**pool.try_read(key).unwrap().unwrap(), 7);
        let ticket = pool.try_reserve_removal(key).unwrap().unwrap();
        assert_eq!(ticket.try_take().ok().as_deref(), Some(&7));
    }

    #[test]
    fn generation_exhaustion_retires_slot_without_consuming_input() {
        let pool = AtomicTypedPool::try_new(1).unwrap();
        pool.slots[0]
            .state
            .store(u64::from(u32::MAX - 1) << 32, Ordering::Relaxed);
        let last = pool.try_insert_from(0, Box::new(7)).unwrap();
        assert_eq!(last.generation, u32::MAX);
        assert_eq!(pool.try_remove(last), Ok(Some(Box::new(7))));
        assert_eq!(pool.try_insert_from(0, Box::new(8)), Err(Box::new(8)));
        assert!(pool.try_read(last).unwrap().is_none());
    }

    #[test]
    fn drop_and_removal_release_each_value_once() {
        struct Count<'a>(&'a AtomicU64);
        impl Drop for Count<'_> {
            fn drop(&mut self) {
                self.0.fetch_add(1, Ordering::Relaxed);
            }
        }
        let dropped = AtomicU64::new(0);
        let pool = AtomicTypedPool::try_new(2).unwrap();
        let first = pool.try_insert_from(0, Count(&dropped)).ok().unwrap();
        let _second = pool.try_insert_from(1, Count(&dropped)).ok().unwrap();
        let value = pool.try_remove(first).unwrap().unwrap();
        drop(pool);
        assert_eq!(dropped.load(Ordering::Relaxed), 1);
        drop(value);
        assert_eq!(dropped.load(Ordering::Relaxed), 2);
    }
}
