//! Diagnostic only: compare portable zeroing and explicit x86-64 SIMD.
//! No SIMD implementation is selected by the library.
#[cfg(target_arch = "x86_64")]
mod x86 {
    use std::{
        arch::x86_64::{
            __m128i, __m256i, _mm_setzero_si128, _mm_storeu_si128, _mm256_setzero_si256,
            _mm256_storeu_si256,
        },
        hint::black_box,
        ptr,
        time::Instant,
    };

    type Kernel = unsafe fn(*mut u8, usize);

    #[inline(never)]
    unsafe fn portable(pointer: *mut u8, len: usize) {
        // SAFETY: the caller provides len writable bytes.
        unsafe { ptr::write_bytes(pointer, 0, len) };
    }

    #[inline(never)]
    #[target_feature(enable = "sse2")]
    unsafe fn sse2(pointer: *mut u8, len: usize) {
        let zero = _mm_setzero_si128();
        let vector_bytes = len / 16 * 16;
        for offset in (0..vector_bytes).step_by(16) {
            // SAFETY: each unaligned store is entirely within len bytes.
            unsafe { _mm_storeu_si128(pointer.add(offset).cast::<__m128i>(), zero) };
        }
        // SAFETY: the remaining bytes form a valid in-bounds tail.
        unsafe { ptr::write_bytes(pointer.add(vector_bytes), 0, len - vector_bytes) };
    }

    #[inline(never)]
    #[target_feature(enable = "avx2")]
    unsafe fn avx2(pointer: *mut u8, len: usize) {
        let zero = _mm256_setzero_si256();
        let vector_bytes = len / 32 * 32;
        for offset in (0..vector_bytes).step_by(32) {
            // SAFETY: each unaligned store is entirely within len bytes.
            unsafe { _mm256_storeu_si256(pointer.add(offset).cast::<__m256i>(), zero) };
        }
        // SAFETY: the remaining bytes form a valid in-bounds tail.
        unsafe { ptr::write_bytes(pointer.add(vector_bytes), 0, len - vector_bytes) };
    }

    fn validate(kernel: Kernel) {
        for offset in 0..64 {
            for len in (0..=129).chain([255, 256, 257, 4095, 4096, 4097]) {
                let mut bytes = vec![0xa5; offset + len + 64];
                // SAFETY: all kernels are supported on this CPU and the
                // tested subrange lies inside the single allocation.
                unsafe { kernel(bytes.as_mut_ptr().add(offset), len) };
                assert!(bytes[..offset].iter().all(|&b| b == 0xa5));
                assert!(bytes[offset..offset + len].iter().all(|&b| b == 0));
                assert!(bytes[offset + len..].iter().all(|&b| b == 0xa5));
            }
        }
    }

    fn measure(kernel: Kernel, bytes: &mut [u8]) -> f64 {
        // Keep the total byte volume comparable while bounding overhead
        // for tiny spans. This measures a repeatedly reused warm region.
        let rounds = (32 * 1024 * 1024 / bytes.len()).clamp(128, 131_072);
        let kernel = black_box(kernel);
        let start = Instant::now();
        for _ in 0..rounds {
            // SAFETY: the selected CPU supports this kernel; the slice
            // supplies exclusive writable bytes for the entire call.
            unsafe { kernel(black_box(bytes.as_mut_ptr()), bytes.len()) };
            black_box(&*bytes);
        }
        start.elapsed().as_secs_f64() * 1e9 / rounds as f64
    }

    pub fn run() {
        let mut kernels: Vec<(&str, Kernel)> = vec![("portable", portable), ("sse2", sse2)];
        if std::is_x86_feature_detected!("avx2") {
            kernels.push(("avx2", avx2));
        }
        for &(_, kernel) in &kernels {
            validate(kernel);
        }
        println!("kernel,bytes,offset,median_ns_per_op");
        for len in [17, 64, 129, 512, 4096, 32768, 262144] {
            for offset in [0, 1, 31] {
                let mut storage = vec![0xa5; len + offset];
                let region = &mut storage[offset..];
                let mut samples: Vec<Vec<f64>> =
                    (0..kernels.len()).map(|_| Vec::with_capacity(7)).collect();
                for &(_, kernel) in &kernels {
                    measure(kernel, region);
                }
                for round in 0..7 {
                    for index in 0..kernels.len() {
                        let variant = (round + index) % kernels.len();
                        samples[variant].push(measure(kernels[variant].1, region));
                    }
                }
                for ((name, _), values) in kernels.iter().zip(&mut samples) {
                    values.sort_by(f64::total_cmp);
                    println!("{name},{len},{offset},{:.3}", values[3]);
                }
            }
        }
    }
}

#[cfg(target_arch = "x86_64")]
fn main() {
    x86::run();
}

#[cfg(not(target_arch = "x86_64"))]
fn main() {
    println!("explicit x86-64 SIMD benchmark not supported on this target");
}
