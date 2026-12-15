/* Standalone Linux x86-64 diagnostic; assembly extracted from Rust example. */
#define _POSIX_C_SOURCE 200809L
#include <assert.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

typedef void (*kernel)(unsigned char *, size_t);
extern void materia_zero_sse2(unsigned char *, size_t);
extern void materia_zero_avx256(unsigned char *, size_t);
extern void materia_zero_avx512(unsigned char *, size_t);
extern void materia_zero_sse2_skip_tail(unsigned char *, size_t);
extern void materia_zero_avx256_skip_tail(unsigned char *, size_t);
extern void materia_zero_avx512_skip_tail(unsigned char *, size_t);

__attribute__((noinline)) static void portable(unsigned char *p, size_t n) {
    memset(p, 0, n);
}

static double now(void) {
    struct timespec t;
    if (clock_gettime(CLOCK_MONOTONIC, &t)) abort();
    return t.tv_sec * 1e9 + t.tv_nsec;
}

static int cmp(const void *a, const void *b) {
    double x = *(const double *)a, y = *(const double *)b;
    return (x > y) - (x < y);
}

static unsigned char *storage(size_t n) {
    void *p = NULL;
    if (posix_memalign(&p, 64, n)) abort();
    return p;
}

static void validate_one(kernel k, size_t len, size_t off) {
    size_t n = 64 + off + len + 64;
    unsigned char *p = storage(n);
    memset(p, 0xa5, n);
    k(p + 64 + off, len);
    for (size_t i = 0; i < n; ++i)
        if (p[i] != ((i >= 64 + off && i < 64 + off + len) ? 0 : 0xa5))
            abort();
    free(p);
}

static void validate(kernel k) {
    size_t extra[] = {511, 512, 513, 4095, 4096, 4097, 65535, 65536, 65537};
    for (size_t off = 0; off < 64; ++off) {
        for (size_t n = 0; n <= 257; ++n) validate_one(k, n, off);
        for (size_t j = 0; j < sizeof(extra) / sizeof(*extra); ++j)
            validate_one(k, extra[j], off);
    }
}

static double measure(kernel k, unsigned char *p, size_t len,
                      size_t stride, size_t blocks) {
    size_t rounds = 32 * 1024 * 1024 / len;
    if (rounds < blocks) rounds = blocks;
    if (rounds > 131072) rounds = 131072;
    double start = now();
    size_t idx = 0;
    for (size_t i = 0; i < rounds; ++i) {
        unsigned char *q = p + idx * stride;
        k(q, len);
        __asm__ volatile("" : : "r"(q) : "memory");
        if (++idx == blocks) idx = 0;
    }
    return (now() - start) / rounds;
}

int main(void) {
    struct { const char *name; kernel fn; } variants[7];
    size_t count = 0;
#define ADD(n, f) do { variants[count].name = (n); variants[count++].fn = (f); } while (0)
    ADD("memset", portable);
    ADD("sse2", materia_zero_sse2);
    ADD("sse2_skip_tail", materia_zero_sse2_skip_tail);
    __builtin_cpu_init();
    if (__builtin_cpu_supports("avx2")) {
        ADD("avx256", materia_zero_avx256);
        ADD("avx256_skip_tail", materia_zero_avx256_skip_tail);
    }
    if (__builtin_cpu_supports("avx512f")) {
        ADD("avx512", materia_zero_avx512);
        ADD("avx512_skip_tail", materia_zero_avx512_skip_tail);
    }
#undef ADD
    for (size_t k = 0; k < count; ++k) {
        validate(variants[k].fn);
        fprintf(stderr, "validated %s: 17088 cases\n", variants[k].name);
    }
    size_t lengths[] = {17, 64, 129, 512, 4096, 32768, 262144};
    size_t offsets[] = {0, 1, 31};
    puts("mode,kernel,bytes,offset,median_ns");
    for (int mode = 0; mode < 2; ++mode) {
        for (size_t j = 0; j < 7; ++j) {
            size_t len = lengths[j];
            if (mode && len < 512) continue;
            size_t stride = (len + 63) / 64 * 64;
            size_t blocks = mode ? 16 * 1024 * 1024 / stride : 1;
            for (size_t a = 0; a < 3; ++a) {
                size_t off = offsets[a];
                unsigned char *mem = storage(stride * blocks + 64);
                memset(mem, 0xa5, stride * blocks + 64);
                double samples[7][7];
                for (size_t k = 0; k < count; ++k)
                    measure(variants[k].fn, mem + off, len, stride, blocks);
                for (size_t r = 0; r < 7; ++r)
                    for (size_t k = 0; k < count; ++k) {
                        size_t v = (k + r) % count;
                        samples[v][r] = measure(variants[v].fn, mem + off, len, stride, blocks);
                    }
                for (size_t k = 0; k < count; ++k) {
                    qsort(samples[k], 7, sizeof(double), cmp);
                    printf("%s,%s,%zu,%zu,%.3f\n", mode ? "stream16m" : "warm",
                           variants[k].name, len, off, samples[k][3]);
                }
                free(mem);
            }
        }
    }
}
