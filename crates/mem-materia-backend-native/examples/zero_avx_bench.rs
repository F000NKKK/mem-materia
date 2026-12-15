//! Diagnostic only: force real SSE2, AVX2/256 and AVX-512F/512 stores.
//! Linux x86-64 System V assembly keeps the library's Rust 1.85 MSRV.
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
mod x86 {
    use std::{arch::global_asm, hint::black_box, ptr, time::Instant};

    global_asm!(
        r#"
.text
.p2align 4
.globl materia_zero_sse2
.type materia_zero_sse2, @function
materia_zero_sse2:
    pxor xmm0, xmm0
    cmp rsi, 64
    jb .Lsse2_vector
.Lsse2_unroll:
    movdqu [rdi], xmm0
    movdqu [rdi + 16], xmm0
    movdqu [rdi + 32], xmm0
    movdqu [rdi + 48], xmm0
    add rdi, 64
    sub rsi, 64
    cmp rsi, 64
    jae .Lsse2_unroll
.Lsse2_vector:
    cmp rsi, 16
    jb .Lsse2_tail
    movdqu [rdi], xmm0
    add rdi, 16
    sub rsi, 16
    jmp .Lsse2_vector
.Lsse2_tail:
    mov rcx, rsi
    xor eax, eax
    rep stosb
    ret
.size materia_zero_sse2, .-materia_zero_sse2

.p2align 4
.globl materia_zero_avx256
.type materia_zero_avx256, @function
materia_zero_avx256:
    vpxor ymm0, ymm0, ymm0
    cmp rsi, 128
    jb .Lavx256_vector
.Lavx256_unroll:
    vmovdqu [rdi], ymm0
    vmovdqu [rdi + 32], ymm0
    vmovdqu [rdi + 64], ymm0
    vmovdqu [rdi + 96], ymm0
    add rdi, 128
    sub rsi, 128
    cmp rsi, 128
    jae .Lavx256_unroll
.Lavx256_vector:
    cmp rsi, 32
    jb .Lavx256_tail
    vmovdqu [rdi], ymm0
    add rdi, 32
    sub rsi, 32
    jmp .Lavx256_vector
.Lavx256_tail:
    mov rcx, rsi
    xor eax, eax
    rep stosb
    vzeroupper
    ret
.size materia_zero_avx256, .-materia_zero_avx256

.p2align 4
.globl materia_zero_avx512
.type materia_zero_avx512, @function
materia_zero_avx512:
    vpxord zmm0, zmm0, zmm0
    cmp rsi, 256
    jb .Lavx512_vector
.Lavx512_unroll:
    vmovdqu64 [rdi], zmm0
    vmovdqu64 [rdi + 64], zmm0
    vmovdqu64 [rdi + 128], zmm0
    vmovdqu64 [rdi + 192], zmm0
    add rdi, 256
    sub rsi, 256
    cmp rsi, 256
    jae .Lavx512_unroll
.Lavx512_vector:
    cmp rsi, 64
    jb .Lavx512_tail
    vmovdqu64 [rdi], zmm0
    add rdi, 64
    sub rsi, 64
    jmp .Lavx512_vector
.Lavx512_tail:
    mov rcx, rsi
    xor eax, eax
    rep stosb
    vzeroupper
    ret
.size materia_zero_avx512, .-materia_zero_avx512

.p2align 4
.globl materia_zero_sse2_skip_tail
.type materia_zero_sse2_skip_tail, @function
materia_zero_sse2_skip_tail:
    pxor xmm0, xmm0
    cmp rsi, 64
    jb .Lsse2_skip_tail_vector
.Lsse2_skip_tail_unroll:
    movdqu [rdi], xmm0
    movdqu [rdi + 16], xmm0
    movdqu [rdi + 32], xmm0
    movdqu [rdi + 48], xmm0
    add rdi, 64
    sub rsi, 64
    cmp rsi, 64
    jae .Lsse2_skip_tail_unroll
.Lsse2_skip_tail_vector:
    cmp rsi, 16
    jb .Lsse2_skip_tail_tail
    movdqu [rdi], xmm0
    add rdi, 16
    sub rsi, 16
    jmp .Lsse2_skip_tail_vector
.Lsse2_skip_tail_tail:
    test rsi, rsi
    jz .Lsse2_skip_tail_done
    mov rcx, rsi
    xor eax, eax
    rep stosb
.Lsse2_skip_tail_done:
    ret
.size materia_zero_sse2_skip_tail, .-materia_zero_sse2_skip_tail

.p2align 4
.globl materia_zero_avx256_skip_tail
.type materia_zero_avx256_skip_tail, @function
materia_zero_avx256_skip_tail:
    vpxor ymm0, ymm0, ymm0
    cmp rsi, 128
    jb .Lavx256_skip_tail_vector
.Lavx256_skip_tail_unroll:
    vmovdqu [rdi], ymm0
    vmovdqu [rdi + 32], ymm0
    vmovdqu [rdi + 64], ymm0
    vmovdqu [rdi + 96], ymm0
    add rdi, 128
    sub rsi, 128
    cmp rsi, 128
    jae .Lavx256_skip_tail_unroll
.Lavx256_skip_tail_vector:
    cmp rsi, 32
    jb .Lavx256_skip_tail_tail
    vmovdqu [rdi], ymm0
    add rdi, 32
    sub rsi, 32
    jmp .Lavx256_skip_tail_vector
.Lavx256_skip_tail_tail:
    test rsi, rsi
    jz .Lavx256_skip_tail_done
    mov rcx, rsi
    xor eax, eax
    rep stosb
.Lavx256_skip_tail_done:
    vzeroupper
    ret
.size materia_zero_avx256_skip_tail, .-materia_zero_avx256_skip_tail

.p2align 4
.globl materia_zero_avx512_skip_tail
.type materia_zero_avx512_skip_tail, @function
materia_zero_avx512_skip_tail:
    vpxord zmm0, zmm0, zmm0
    cmp rsi, 256
    jb .Lavx512_skip_tail_vector
.Lavx512_skip_tail_unroll:
    vmovdqu64 [rdi], zmm0
    vmovdqu64 [rdi + 64], zmm0
    vmovdqu64 [rdi + 128], zmm0
    vmovdqu64 [rdi + 192], zmm0
    add rdi, 256
    sub rsi, 256
    cmp rsi, 256
    jae .Lavx512_skip_tail_unroll
.Lavx512_skip_tail_vector:
    cmp rsi, 64
    jb .Lavx512_skip_tail_tail
    vmovdqu64 [rdi], zmm0
    add rdi, 64
    sub rsi, 64
    jmp .Lavx512_skip_tail_vector
.Lavx512_skip_tail_tail:
    test rsi, rsi
    jz .Lavx512_skip_tail_done
    mov rcx, rsi
    xor eax, eax
    rep stosb
.Lavx512_skip_tail_done:
    vzeroupper
    ret
.size materia_zero_avx512_skip_tail, .-materia_zero_avx512_skip_tail
"#
    );

    type Kernel = unsafe extern "C" fn(*mut u8, usize);

    unsafe extern "C" {
        fn materia_zero_sse2(pointer: *mut u8, len: usize);
        fn materia_zero_sse2_skip_tail(pointer: *mut u8, len: usize);
        fn materia_zero_avx256(pointer: *mut u8, len: usize);
        fn materia_zero_avx256_skip_tail(pointer: *mut u8, len: usize);
        fn materia_zero_avx512(pointer: *mut u8, len: usize);
        fn materia_zero_avx512_skip_tail(pointer: *mut u8, len: usize);
    }

    #[inline(never)]
    unsafe extern "C" fn portable(pointer: *mut u8, len: usize) {
        // SAFETY: the caller supplies the exclusive writable region.
        unsafe { ptr::write_bytes(pointer, 0, len) };
    }

    fn aligned_offset(bytes: &[u8]) -> usize {
        (64 - bytes.as_ptr().addr() % 64) % 64
    }

    fn validate(kernel: Kernel) {
        for offset in 0..64 {
            for len in (0..=257).chain([511, 512, 513, 4095, 4096, 4097, 65535, 65536, 65537]) {
                let mut bytes = vec![0xa5; len + offset + 192];
                let start = aligned_offset(&bytes) + 64 + offset;
                // SAFETY: CPU capability checked before selecting kernel;
                // the test region lies inside this exclusive allocation.
                unsafe { kernel(bytes.as_mut_ptr().add(start), len) };
                assert!(bytes[..start].iter().all(|&b| b == 0xa5));
                assert!(bytes[start..start + len].iter().all(|&b| b == 0));
                assert!(bytes[start + len..].iter().all(|&b| b == 0xa5));
            }
        }
    }

    fn measure(kernel: Kernel, bytes: &mut [u8], len: usize, stride: usize, blocks: usize) -> f64 {
        let rounds = (32 * 1024 * 1024 / len).clamp(blocks, 131_072);
        let kernel = black_box(kernel);
        let start = Instant::now();
        for index in 0..rounds {
            let offset = index % blocks * stride;
            // SAFETY: all blocks lie within bytes and are exclusively
            // writable; runtime CPU checks precede any vector execution.
            unsafe { kernel(black_box(bytes.as_mut_ptr().add(offset)), len) };
            black_box(&bytes[offset..offset + len]);
        }
        start.elapsed().as_secs_f64() * 1e9 / rounds as f64
    }

    pub fn run() {
        let mut kernels: Vec<(&str, Kernel)> = vec![
            ("portable", portable),
            ("sse2", materia_zero_sse2),
            ("sse2_skip_tail", materia_zero_sse2_skip_tail),
        ];
        if std::is_x86_feature_detected!("avx2") {
            kernels.push(("avx256", materia_zero_avx256));
            kernels.push(("avx256_skip_tail", materia_zero_avx256_skip_tail));
        }
        if std::is_x86_feature_detected!("avx512f") {
            kernels.push(("avx512", materia_zero_avx512));
            kernels.push(("avx512_skip_tail", materia_zero_avx512_skip_tail));
        }
        eprintln!(
            "detected kernels: {:?}",
            kernels.iter().map(|(name, _)| name).collect::<Vec<_>>()
        );
        for &(_, kernel) in &kernels {
            validate(kernel);
        }
        println!("mode,kernel,bytes,offset,median_ns_per_op");
        for mode in ["warm", "stream16m"] {
            for len in [17_usize, 64, 129, 512, 4096, 32768, 262144] {
                if mode == "stream16m" && len < 512 {
                    continue;
                }
                let stride = len.div_ceil(64) * 64;
                let blocks = if mode == "warm" {
                    1
                } else {
                    (16 * 1024 * 1024 / stride).max(1)
                };
                for offset in [0, 1, 31] {
                    let mut storage = vec![0xa5; stride * blocks + 128];
                    let start = aligned_offset(&storage) + offset;
                    let region = &mut storage[start..start + stride * blocks];
                    assert_eq!(region.as_ptr().addr() % 64, offset);
                    let mut samples: Vec<Vec<f64>> =
                        (0..kernels.len()).map(|_| Vec::with_capacity(7)).collect();
                    for &(_, kernel) in &kernels {
                        measure(kernel, region, len, stride, blocks);
                    }
                    for round in 0..7 {
                        for i in 0..kernels.len() {
                            let variant = (round + i) % kernels.len();
                            samples[variant].push(measure(
                                kernels[variant].1,
                                region,
                                len,
                                stride,
                                blocks,
                            ));
                        }
                    }
                    for ((name, _), values) in kernels.iter().zip(&mut samples) {
                        values.sort_by(f64::total_cmp);
                        println!("{mode},{name},{len},{offset},{:.3}", values[3]);
                    }
                }
            }
        }
    }
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
fn main() {
    x86::run();
}

#[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
fn main() {
    println!("explicit System V x86-64 SIMD diagnostic unavailable on this target");
}
