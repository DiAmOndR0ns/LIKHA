# Changelog

All notable releases of **Likha** are documented here.

## [2.1.0] — Reliability, Validation & Real-World Testing
- **Real-World Applications & CLI Ergonomics:** Added `examples/task_manager/` (multi-module CLI with local package dependency `task_validation`, inheritance, closures, collections, JSON persistence, and Markdown export) and `examples/student_manager/` (SQLite CLI with migrations, parameterized CRUD, atomic `bulk-import` transactions with rollback, and JSON export). Added `likha run [--vm] [--release] [file.src] [-- <args>...]` script argument forwarding matching standalone executables.
- **Interpreter & VM Compatibility:** Harmonized `MAX_CALL_DEPTH = 64` and constructor overflow error formatting across Interpreter and VM; added comprehensive 3-engine differential compatibility suite (`tests/v21_m2_interp_vm_compat_integration.rs`).
- **Frontend & Runtime Hardening:** Added parser nesting guards (`MAX_EXPR_DEPTH = 64`, `MAX_BLOCK_DEPTH = 64`), error-flood caps, lexer overflow rejection for non-finite numeric literals, accurate multiline-string error lines, transitive import error location wrapping in `loader.rs`, local `{ path = "..." }` dependency fallback for IDE/LSP, and uncatchable cooperative interruption (`set_interrupt_flag`) + execution step limits (`set_max_steps`) on both Interpreter and VM.
- **Fuzz & Property-Based Testing:** Added dev-only `proptest` suite (`tests/v21_m5_proptest_fuzz_integration.rs`) covering lexer, parser, compiler, bytecode decoding, differential execution, and formatter idempotence, plus standalone `cargo-fuzz` crate (`fuzz/`) with 6 libFuzzer targets.
- **Performance & Resource Validation:** Expanded benchmark suite to 10 workloads (`examples/benchmarks/`) and upgraded `likha bench` with `--suite`, `min/median/max` timings, `.lbc` bytecode sizes, host/build metadata, and Linux RSS reporting (`docs/PERFORMANCE_REPORT.md`).
- **Security & Dependency Validation:** Hardened `crypto.rs` (`random_bytes` 256-bit/block entropy seed, PBKDF2 minimum iterations & salt length, strict JWT `alg` & JSON object payload validation, strict base64url decoding) and `http.rs` (HTTP client CRLF injection rejection & 16 MiB / 128-header response caps preventing remote OOM DoS). Documented findings and supply-chain inventory in `docs/SECURITY_ASSESSMENT.md`.
- **Code Quality, CI & DX Validation:** Declared `rust-version = "1.88"`, added `cargo fmt --check`, strict `cargo clippy -- -D warnings`, and VS Code extension tests to GitHub Actions CI, updated VS Code extension to `v2.1.0`, and published `docs/KNOWN_LIMITATIONS.md` and `docs/INSTALL_VALIDATION.md`.

## [2.0.0] — Stable Ecosystem Release (Milestone 7)
- Finalized authoritative `LANGUAGE_SPEC.md` for Likha v2.0.
- Added complete developer documentation suite: `docs/GETTING_STARTED.md`, `docs/CLI.md`, `docs/STDLIB.md`, `docs/BACKEND_TUTORIAL.md`, `CONTRIBUTING.md`, `CHANGELOG.md`, and `RELEASE_PROCESS.md`.
- Updated VS Code extension manifest to `v2.0.0` (`likha-lang-2.0.0.vsix`).
- Added automated documentation-example verification suite (`tests/milestone7_docs_examples_integration.rs`).

## [1.9.0] — Performance & Compatibility (Milestone 6)
- Added VM bytecode superinstructions (`AddLocalConst`, `SubLocal`, `LoadLocalSubConst`) across `bytecode.rs`, `compiler.rs`, and `vm.rs` (~9.1x VM speedup over Interpreter on `examples/benchmark.src`).
- Expanded LLVM IR backend (`src/llvm_ir.rs`) with `for x in range(...)`, `abs()`, `min()`/`max()`, `len(str)`, and string `==`/`!=` across Windows, Linux, and macOS target triples.
- Added reproducible `likha bench [file.src] [--runs N] [--json]` CLI profiler and `COMPATIBILITY.md`.

## [1.8.0] — Standard Library Expansion (Milestone 5)
- Added 4 pure-Rust native modules: `import datetime`, `import path`, `import collections`, and `import testing`.
- Added built-in `likha test [--vm] [path]` test discovery and execution runner.
- Expanded `http` client with `http.put`, `http.patch`, `http.delete` and `database` with `db.scalar()` and `db.tables()`.

## [1.7.0] — Runtime & Backend Hardening (Milestone 4)
- Hardened HTTP server (`src/http.rs`) with bounded concurrent socket I/O (`503` backpressure), request body/header limits (`413`/`431`), socket timeouts (`408`), security headers, CRLF header sanitization, and graceful shutdown (`app.stop()`).
- Hardened JWT (`exp`/`nbf`/non-empty secret), added `crypto.constant_time_eq`, `env_load`, `env_require`, and structured `import logging` with automatic secret redaction.
- Hardened SQLite (`WAL` mode, 5s `busy_timeout`, `db.checkpoint()` on close/drop, duplicate migration checks, `BEGIN IMMEDIATE`).
- Added `DEPLOYMENT.md` production & TLS reverse-proxy guide.

## [1.6.0] — Package & Module Ecosystem (Milestone 3)
- Extended `likha.toml` with `[dependencies]`, `likha` compatibility rules, and `likha init --lib`.
- Added `src/package.rs` with SemVer resolution, transitive dependency/conflict/cycle checks, local cache & registry, deterministic `likha.lock`, and SHA-256 package integrity verification.
- Added `likha add`, `remove`, `install [--frozen]`, `update`, and `publish`, with transparent `import <pkg>` across Interpreter, VM, standalone `.exe`, and LSP.

## [1.5.0] — Developer Experience & Tooling (Milestone 2)
- Added canonical 4-space formatter (`src/formatter.rs`, `likha fmt [--check]`, LSP `textDocument/formatting`).
- Added Levenshtein *"Did you mean?"* diagnostics across `sema.rs` and `runtime.rs`.
- Added Debug Adapter Protocol server (`src/dap.rs`, `likha dap`) and VS Code `F5` debugging.
- Added zero-npm VSIX packager (`scripts/package-vsix.ps1`) and automated Node.js extension tests (`editors/vscode-likha/test/extension.test.js`).

## [1.4.0] — Language Server Protocol (Milestone 1)
- Built zero-dependency LSP 3.17 server (`src/lsp/`, `likha lsp`, `likha-lsp`) with real-time diagnostics, context-aware autocomplete, hover docs, go-to-definition, and signature help, integrated into `editors/vscode-likha/`.

## [1.2.0 – 1.3.0] — Full Backend Platform & SDK Distribution
- Added bundled SQLite (`import database` + `db.migrate`), HTTP router & client (`import http` + middleware), pure-Rust cryptography (`import crypto`), `likha init` scaffolder, `examples/student_api/`, Windows/Unix installers, and Docker templates.

## [0.1.0 – 1.1.0] — Core Language, VM, OOP, Modules & Native Builds
- Lexer, Pratt parser, AST, semantic analyzer, tree-walk interpreter, stack bytecode VM (`.lbc`), standalone native executables (`--emit exe`), LLVM IR emitter (`--emit ll`), classes/inheritance/`super`, immutable tuples & destructuring, namespaced imports, JSON, OS scripting, and REPL.
