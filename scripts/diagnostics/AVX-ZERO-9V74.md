# AVX zeroing diagnostic: AMD EPYC 9V74

2026-12-15. Local Linux x86-64 KVM guest, AMD EPYC 9V74, CPU 0 pinned,
GCC 14.2.0, glibc 2.41. CPU flags include AVX2 and AVX512F. Cgroup CPU quota
4 CPUs; no exclusive host/core reservation, no frequency telemetry.
Rust toolchain unavailable locally; the standalone C harness executed
instruction-equivalent assembly from the Rust diagnostic, not the Rust
library or its benchmark binary. All seven kernels passed 17,088 boundary
cases in each of seven process runs (including memset and SSE2).
Seven alternating internal measurements per case, median of seven process
medians. Values are ns per operation, not measured CPU cycles.

Aligned warm region:

| Bytes | memset | AVX256 | AVX256 skip tail | AVX512 | AVX512 skip tail |
|---:|---:|---:|---:|---:|---:|
|17|3.543|3.565|3.571|3.582|3.553|
|64|3.672|4.147|3.901|3.720|3.224|
|129|3.698|3.905|3.945|3.997|3.902|
|512|4.622|7.415|4.760|7.236|5.043|
|4096|35.015|39.541|36.365|39.504|36.175|
|32768|279.847|294.693|299.152|279.955|292.972|
|262144|2293.078|2258.648|2263.812|2374.438|2308.094|

Aligned 16 MiB working set:

| Bytes | memset | AVX256 | AVX256 skip tail | AVX512 | AVX512 skip tail |
|---:|---:|---:|---:|---:|---:|
|512|7.078|8.560|7.120|8.556|7.177|
|4096|51.496|53.685|51.748|49.710|49.177|
|32768|451.399|435.174|416.270|441.551|432.915|
|262144|3666.742|3448.211|3315.281|3473.727|3395.641|

Unaligned offset 31, 256 KiB streaming: memset 3531.852 ns,
AVX256 skip tail 3881.906 ns, AVX512 skip tail 4056.852 ns.
Skipping empty REP STOSB improves several hand-written kernels. No
consistent superiority over the platform memset across sizes/alignment.
Keep explicit vectors diagnostic-only. Reproduce (Linux x86-64 only):

```sh
python3 scripts/diagnostics/build_zero_avx.py /tmp/materia-avx
for i in 1 2 3 4 5 6 7; do
  taskset -c 0 /tmp/materia-avx/zero_bench > "/tmp/materia-avx/run-$i.csv"
done
objdump -d --disassemble=materia_zero_avx512 /tmp/materia-avx/zero_bench
```

Select an available CPU in taskset. This harness has different loop overhead
from the Rust diagnostic; do not combine timings across harnesses or hosts.
