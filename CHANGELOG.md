# Changelog

All notable releases of **Likha** are documented here.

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
