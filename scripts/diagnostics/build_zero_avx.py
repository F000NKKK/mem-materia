#!/usr/bin/env python3
"""Build a standalone C harness from the Rust diagnostic's exact assembly."""
import os
from pathlib import Path
import re
import subprocess
import sys

root = Path(__file__).resolve().parents[2]
source = root / "crates/mem-materia-backend-native/examples/zero_avx_bench.rs"
out = Path(sys.argv[1] if len(sys.argv) > 1 else "/tmp/materia-avx").resolve()
out.mkdir(parents=True, exist_ok=True)
assembly = re.search(r'global_asm!\(\s*r#"\n(.*?)"#\s*\);', source.read_text(), re.S)
if not assembly:
    raise SystemExit("assembly not found")
asm = out / "zero_kernels.S"
asm.write_text('.intel_syntax noprefix\n' + assembly[1] +
               '\n.section .note.GNU-stack,"",@progbits\n')
subprocess.run([
    os.environ.get("CC", "gcc"), "-O3", "-Wall", "-Wextra", "-Werror",
    str(root / "scripts/diagnostics/zero_avx_bench.c"), str(asm),
    "-o", str(out / "zero_bench"),
], check=True)
print(out / "zero_bench")
