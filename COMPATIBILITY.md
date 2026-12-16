# Likha Execution Backends, Performance & Compatibility Guide (`v2.1`)

Likha provides **four execution targets** from one shared frontend (`lexer`, `parser`, `loader`, `sema`), designed for predictable cross-platform behavior across **Windows**, **Linux**, and **macOS**.

---

## 1. Execution Backend Comparison

| Feature | Tree-Walk Interpreter (`likha run`) | Stack Bytecode VM (`likha run --vm`) | Standalone Native Exe (`--emit exe`) | Direct LLVM IR (`--emit ll` / `llvm-exe`) |
|---|---|---|---|---|
| Numbers, Strings, Bools, Null | Full | Full | Full | Full |
| Variables, `if`/`elif`/`else`, `while`, `break`/`continue` | Full | Full | Full | Full |
| `for x in range(...)` loops | Full | Full | Full | Full |
| Dynamic `for x in list/dict/str` | Full | Full | Full | Use `--emit exe` |
| Top-level & recursive functions | Full | Full | Full | Full (numeric args/returns) |
| Closures & lambdas | Full | Full | Full | Use `--emit exe` |
| Lists, Tuples, Dicts, Destructuring | Full | Full | Full | Use `--emit exe` |
| OOP (`class`, inheritance, `super`) | Full | Full | Full | Use `--emit exe` |
| `try`/`catch` | Full | Full | Full | Use `--emit exe` |
| Math/string intrinsics (`abs`, `min`, `max`, `len(str)`, `==`/`!=`) | Full | Full | Full | Full |
| All 8 native modules (`database`, `http`, `crypto`, `logging`, `datetime`, `path`, `collections`, `testing`) | Full | Full | Full | Use `--emit exe` |
| External packages (`likha add` / `likha.lock`) | Full | Full | Full (bundled) | Use `--emit exe` |
| DAP interactive debugging (`likha dap`) | Full | — | — | — |
| Nested call depth limit (`MAX_CALL_DEPTH`) | 64 frames | 64 frames | 64 frames | Native stack |
| Relative speed (`examples/benchmark.src`) | 1.0x baseline | ~5–9x faster | ~5–9x faster (self-contained binary) | Native LLVM O2/O3 (numeric subset) |

### When to Choose Each Backend
- **Development & Debugging:** `likha run` (instant startup, supports `likha dap` breakpoints & stepping) or `likha run --vm`.
- **Production Services & Scripts:** `likha run --vm --release` or `likha build --emit exe --release` (self-contained binary bundling bytecode + runtime + all installed packages).
- **Numeric AOT / Cross-Target IR:** `likha build --emit ll --target <triple>` (emits portable LLVM IR targeting Windows MSVC, Linux GNU, macOS x86_64/ARM64).

---

## 2. Reproducible Benchmarking

Run the built-in profiler on the standard benchmark suite or any `.src` file:

```bash
# Default suite (examples/benchmark.src), 3 median runs
likha bench

# Custom run count or machine-readable JSON for CI tracking
likha bench examples/benchmark.src --runs 5
likha bench examples/benchmark.src --runs 5 --json
```

### Bytecode Optimizations (`--release`)
- Constant folding (arithmetic, string concatenation, comparisons, boolean logic)
- Dead-branch & dead-code elimination + jump threading
- Register-cached active `CallFrame` and `FxHashMap` VM globals
- Specialized superinstructions:
  - `AddLocal` & `AddLocalConst` (zero-stack-traffic `local += const` for Numbers & in-place String buffer append)
  - `SubLocal` & `LoadLocalSubConst` (1-instruction `local -= expr` and `local - const` for recursion & loops)
  - `InvokeMethod` (zero-allocation direct class/native method dispatch)

---

## 3. Memory Management Architecture

Likha uses deterministic reference counting (`Rc<RefCell<...>>` for mutable Lists, Dicts, Instances, Upvalues, and `Rc<...>` for immutable Tuples, Classes, Modules, and compiled `FunctionChunk`s):
- **Advantages:** Deterministic reclamation with zero stop-the-world GC pauses (predictable tail latency for HTTP APIs), automatic `Drop` cleanup (such as SQLite WAL checkpointing on `DatabaseHandle`), and straightforward FFI integration with Rust libraries (`rusqlite`).
- **Known Limitation:** Reference cycles created purely in Likha code (for example, a Dict or Instance that references itself directly) are not collected by a cycle-collecting GC during the lifetime of a long-running process. For long-lived server processes, avoid storing cyclical references across requests; store IDs or flat request-scoped structures instead.

---

## 4. Supported Platform Targets

Verified via GitHub Actions CI across **Windows**, **Linux**, and **macOS**:
- `x86_64-pc-windows-msvc` (PE `.exe`)
- `x86_64-unknown-linux-gnu` (ELF)
- `aarch64-apple-darwin` (Mach-O ARM64)
- `x86_64-apple-darwin` (Mach-O x86_64)
- `lbc-vm` (portable cross-platform `.lbc` bytecode)

List targets anytime with `likha target list`.
