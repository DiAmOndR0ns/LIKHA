# Likha v2.1 Performance & Resource Validation Guide

This document defines Likha's reproducible benchmarking methodology, 10-workload validation suite, resource reporting, and observed optimization opportunities.

> **Measurement principle:** Performance comparisons are only valid when run on equivalent workloads, comparable build profiles (`--release` vs. `debug`), multiple iterations, and the same host hardware. Always report `build_profile`, `host`, `cpu_count`, `runs`, and `min / median / max` timings from `likha bench --json`.

---

## 1. Benchmark Workloads (`examples/benchmarks/`)

| # | File | Workload Category |
|---|---|---|
| 1 | `01_fibonacci.src` | Recursive `fib(20)` function call & return dispatch |
| 2 | `02_arithmetic_loops.src` | Tight numeric loop (`40,000` iterations, arithmetic & modulo) |
| 3 | `03_string_manipulation.src` | String concatenation, `split`, `join`, `slice`, `replace`, `upper` |
| 4 | `04_collections_large.src` | 2,000-element list creation, `collections.sort`, `unique`, `counter`, `chunk`, `set_intersect` |
| 5 | `05_json_serde.src` | 200-record nested JSON serialization (`json_stringify`) & parsing (`json_parse`) |
| 6 | `06_module_imports.src` | Multi-module loading (`helper_math.src`, `helper_text.src`), namespaced imports & cross-module calls |
| 7 | `07_sqlite_crud.src` | In-memory SQLite transaction with 400 parameterized inserts, indexed `SELECT`, `UPDATE`, and `COUNT(*)` |
| 8 | `08_http_processing.src` | HTTP router registration, CORS/security middleware setup, and 500 JSON request/response passes |
| 9 | `09_bytecode_closures_oop.src` | Class inheritance (`super`), method dispatch, and closure allocation in a 4,000-iteration loop |
| 10 | `10_llvm_numeric.src` | Numeric `for ... in range(...)` loop, `abs`/`min`/`max`, and string equality (also emits LLVM IR via `--emit ll`) |

The original combined benchmark (`examples/benchmark.src`) remains available for backward-compatible comparisons.

---

## 2. Running Reproducible Benchmarks

Always build or install with `--release` before recording production performance numbers (debug Rust builds are significantly slower due to disabled LLVM optimizations and overflow checks):

```bash
# Single file with 20 iterations (human-readable min / median / max + frontend/compile separation)
likha bench examples/benchmark.src --runs 20

# Full 10-workload validation suite (human-readable)
likha bench --suite --runs 10

# Full 10-workload suite as machine-readable JSON (includes host, os, arch, cpu_count, build_profile, bytecode size, RSS on Linux)
likha bench --suite --runs 10 --json
```

### What `likha bench` Separates
1. **Frontend (`frontend_ms`):** File loading, transitive import resolution, lexing, parsing, and semantic analysis.
2. **Compilation (`compile_debug_ms`, `compile_release_ms`):** Bytecode emission plus instruction count (`debug_instructions` -> `release_instructions`) and encoded `.lbc` size (`lbc_debug_bytes` -> `lbc_release_bytes`).
3. **Pure Execution (`min_ms` / `median_ms` / `max_ms`):** Timed per engine (`Interpreter`, `VM debug`, `VM release`) across `runs` iterations with output captured into an in-memory buffer so terminal I/O does not distort measurements.
4. **Memory / Footprint:** `.lbc` bytecode sizes on all platforms, plus process Resident Set Size (`rss_kb` from `/proc/self/status`) on Linux hosts.

---

## 3. Measured Baseline Results (`v2.1.0`)

Measured with `likha bench --suite --runs 3` on `x86_64-pc-windows-msvc` (Rust `--release` build, 4 logical CPUs):

| # | Workload | Frontend (ms) | Compile Rel (ms) | .lbc Bytes | Interpreter Med (ms) | VM Release Med (ms) [min / max] | VM Speedup |
|---|---|---:|---:|---:|---:|---:|---:|
| 1 | `01_fibonacci.src` | 3.65 | 0.02 | 352 | 22.80 | 2.79 [2.55 / 2.82] | **8.17x** |
| 2 | `02_arithmetic_loops.src` | 0.76 | 0.01 | 428 | 25.24 | 4.58 [3.34 / 5.21] | **5.51x** |
| 3 | `03_string_manipulation.src` | 0.79 | 0.01 | 667 | 12.63 | 0.88 [0.87 / 1.24] | **14.42x** |
| 4 | `04_collections_large.src` | 0.81 | 0.01 | 1,091 | 3.79 | 2.24 [2.12 / 2.96] | **1.69x** |
| 5 | `05_json_serde.src` | 0.62 | 0.01 | 931 | 1.36 | 1.13 [0.99 / 1.13] | **1.20x** |
| 6 | `06_module_imports.src` | 2.16 | 0.03 | 1,822 | 7.79 | 1.40 [1.19 / 1.47] | **5.57x** |
| 7 | `07_sqlite_crud.src` | 0.93 | 0.01 | 1,339 | 2.86 | 2.10 [2.09 / 2.33] | **1.36x** |
| 8 | `08_http_processing.src` | 0.99 | 0.03 | 1,899 | 6.01 | 4.48 [3.82 / 4.96] | **1.34x** |
| 9 | `09_bytecode_closures_oop.src` | 1.77 | 0.02 | 1,428 | 21.32 | 5.01 [4.87 / 5.22] | **4.26x** |
| 10 | `10_llvm_numeric.src` | 0.99 | 0.02 | 991 | 3.70 | 0.49 [0.46 / 0.51] | **7.59x** |

*Observation:* Compute-heavy Likha loops, recursion, string buffer building, module dispatch, and OOP achieve **4.3x–14.4x** speedups on the optimizing VM, while native-Rust-bound workloads (SQLite, JSON, collections, HTTP formatting) see smaller speedups (**1.2x–1.7x**) because execution time is dominated by the shared Rust runtime rather than bytecode dispatch.

---

## 4. Documented Optimization Opportunities

Based on profiling Likha's interpreter, bytecode compiler, and VM:

1. **NaN-boxed / compact `Value` representation:** `Value` is currently a Rust `enum` (`~24–32 bytes`); packing numbers, booleans, `null`, and pointer tags into 8–16 bytes would reduce stack cache pressure in tight loops.
2. **Inline caching for property & method lookups:** `GetProp` and `InvokeMethod` currently hash-lookup `InstanceValue.fields` and `ClassValue.methods` by string name on each access. A monomorphic inline cache per call site would accelerate OOP-heavy workloads.
3. **Dedicated integer fast-path / `for i in range(...)` VM opcode:** `for x in range(N)` currently allocates a `List` via `MakeIter`; emitting a specialized range-iterator opcode would eliminate list allocation for numeric `for` loops.
4. **String interning for identifiers and dictionary keys:** Interning constant strings at compile time would make `Dict` key lookups and global/property lookups pointer-equality checks instead of string comparisons.
5. **Arena/bump allocation or cycle detection for long-running services:** Deterministic `Rc<RefCell<...>>` avoids GC pauses, and adding an optional cycle-breaker or weak-reference primitive would protect long-lived services against accidental self-referential object graphs.
