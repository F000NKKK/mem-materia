//! Aligned allocation and fixed-layout pool microbenchmarks.
use std::{
    alloc::{GlobalAlloc, Layout, System},
    hint::black_box,
    sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed},
    time::Instant,
};

use mem_materia_backend_native::{AlignedPool, GlobalHeap};
use mem_materia_platform::StorageProvider;

struct Counting;
static ENABLED: AtomicBool = AtomicBool::new(false);
static CALLS: AtomicUsize = AtomicUsize::new(0);

// SAFETY: all allocator methods forward their original arguments to System.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let pointer = unsafe { System.alloc(layout) };
        if ENABLED.load(Relaxed) && !pointer.is_null() {
            CALLS.fetch_add(1, Relaxed);
        }
        pointer
    }
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        let pointer = unsafe { System.alloc_zeroed(layout) };
        if ENABLED.load(Relaxed) && !pointer.is_null() {
            CALLS.fetch_add(1, Relaxed);
        }
        pointer
    }
    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        unsafe { System.dealloc(pointer, layout) };
    }
    unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        let pointer = unsafe { System.realloc(pointer, layout, size) };
        if ENABLED.load(Relaxed) && !pointer.is_null() {
            CALLS.fetch_add(1, Relaxed);
        }
        pointer
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

const COUNT: usize = 32_768;

fn measure(name: &str, bytes: usize, mut run: impl FnMut()) {
    run();
    run();
    let mut samples = [0.0; 7];
    for sample in &mut samples {
        let start = Instant::now();
        run();
        *sample = start.elapsed().as_secs_f64() * 1e9 / COUNT as f64;
    }
    samples.sort_by(f64::total_cmp);
    CALLS.store(0, Relaxed);
    ENABLED.store(true, Relaxed);
    run();
    ENABLED.store(false, Relaxed);
    println!(
        "{name},{bytes},{COUNT},{:.3},{}",
        samples[3],
        CALLS.load(Relaxed)
    );
}

fn main() {
    println!("case,bytes,operations,median_ns_per_op,alloc_calls");
    for size in [64, 512, 4096, 16384] {
        let layout = Layout::from_size_align(size, 64).unwrap();
        let pool = AlignedPool::new(layout, 64).unwrap();
        let mut heap = Vec::with_capacity(64);
        let mut leases = Vec::with_capacity(64);
        measure("heap_single", size, || {
            for _ in 0..COUNT {
                let mut storage = GlobalHeap.allocate(layout).unwrap();
                black_box(storage.as_ref());
                storage.as_mut()[0] = 42;
                drop(black_box(storage));
            }
        });
        measure("pool_single", size, || {
            for _ in 0..COUNT {
                let mut storage = pool.allocate(layout).unwrap();
                black_box(storage.as_ref());
                storage.as_mut()[0] = 42;
                drop(black_box(storage));
            }
        });
        measure("heap_batch64", size, || {
            for _ in 0..COUNT / 64 {
                for _ in 0..64 {
                    let mut storage = GlobalHeap.allocate(layout).unwrap();
                    black_box(storage.as_ref());
                    storage.as_mut()[0] = 42;
                    heap.push(storage);
                }
                black_box(&heap);
                heap.clear();
            }
        });
        measure("pool_batch64", size, || {
            for _ in 0..COUNT / 64 {
                for _ in 0..64 {
                    let mut storage = pool.allocate(layout).unwrap();
                    black_box(storage.as_ref());
                    storage.as_mut()[0] = 42;
                    leases.push(storage);
                }
                black_box(&leases);
                leases.clear();
            }
        });
        assert!(pool.try_acquire().is_ok());
    }
}
