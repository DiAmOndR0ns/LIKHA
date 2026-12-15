# LIKHA — Compiler Architecture and Cross-Platform Development Blueprint

**Project:** Likha Programming Language  
**Current Version:** v2.0.0  
**Implementation Language:** Rust  
**Language Type:** Dynamically typed, general-purpose programming language  
**Execution Model:** Tree-walk interpreter (`src/interpreter.rs`), Stack Bytecode VM (`src/vm.rs`), Standalone Native Executables (`src/native.rs`), & LLVM IR Backend (`src/llvm_ir.rs`)  
**Source File Extension:** `.src`  
**Compiled Bytecode Extension:** `.lbc`  
**Motto:** *Write once. Build anywhere.*

---

## 1. Project Vision

Likha is a Filipino-inspired, general-purpose programming language whose name comes from the Filipino word *likha*, meaning creation.

The long-term objective is to make Likha cross-platform across **Windows**, **Linux**, and **macOS**, supporting both interpreted execution and compilation into portable bytecode (`.lbc`) and standalone native executables.

---

## 2. Compilation Pipeline

```text
Source Code (.src)
  └─▶ 1. Lexer              (src/lexer.rs, src/token.rs)           [Done]
  └─▶ 2. Parser & AST       (src/parser.rs, src/ast.rs)            [Done]
  └─▶ 3. Semantic Analysis  (src/sema.rs — `likha check`)          [Done]
        ├─▶ Tree-Walk Interpreter (src/interpreter.rs)             [Done — preserved for parity]
        └─▶ 4. Bytecode Compiler & .lbc Format (src/bytecode.rs, src/compiler.rs) [Done — v0.4.0]
              ├─▶ 5. Likha Virtual Machine (src/vm.rs, src/runtime.rs)            [Done — v0.5.0]
              ├─▶ 6. Compiler CLI & Cross-Platform CI (main.rs, ci.yml)           [Done — v0.6.0]
              └─▶ 7. Native Executables & LLVM IR (native.rs, llvm_ir.rs)         [Done — v0.7.0]
```

The frontend (lexer, parser, AST, semantic analyzer) remains strictly platform-independent.

### A. Frontend & Semantic Analysis (`src/sema.rs`)
Because Likha is dynamically typed, semantic analysis validates structural and lexical correctness without imposing static type restrictions:
- Lexical scope & name resolution (including built-ins, shadowing, and block/function scopes)
- Undefined variable read and assignment detection
- Static control-flow validation (`return` only inside functions; `break`/`continue` only inside loops, reset across function boundaries)
- Static arity validation for direct calls to known functions and built-ins
- Accurate source `(line, column)` diagnostics

### B. Intermediate Representation (IR) & Bytecode (`.lbc`) — Planned v0.4.0
- Platform-independent instruction set supporting constants, locals/globals, closures/upvalues, jumps, loops, lists, dicts, `try`/`catch`, built-ins, and source-line metadata.
- Portable binary `.lbc` format with magic header, version tag, constant pool, function prototypes, and bytecode validator.

### C. Likha Virtual Machine (VM) — Planned v0.5.0
- Stack-based Rust VM executing `.lbc` bytecode with operand stacks, call frames, closures, shared runtime values, and full semantic parity with the tree-walk interpreter.
- Both the interpreter and VM stay operational and differential-tested against each other.

### D. Native Compilation Backend — Planned v0.7.0+
- LLVM-based code generation targeting:
  - Windows PE (`x86_64-pc-windows-msvc` → `.exe`)
  - Linux ELF (`x86_64-unknown-linux-gnu`)
  - macOS Mach-O (`aarch64-apple-darwin`, `x86_64-apple-darwin`)

---

## 3. Target Workspace Layout (Incremental Evolution)

As the compiler grows, the single `likha` crate will evolve incrementally into a Cargo workspace while preserving working functionality at every step:

```text
likha/
├── Cargo.toml
├── crates/
│   ├── likha-cli/
│   ├── likha-lexer/
│   ├── likha-parser/
│   ├── likha-ast/
│   ├── likha-sema/
│   ├── likha-runtime/
│   ├── likha-interpreter/
│   ├── likha-ir/
│   ├── likha-bytecode/
│   ├── likha-vm/
│   └── likha-compiler/
├── examples/
├── tests/
├── ARCHITECTURE.md
├── LANGUAGE_SPEC.md
└── README.md
```

---

## 4. CLI Roadmap

| Command | Purpose | Status |
|---|---|---|
| `likha init [--lib] [name]` | Scaffold a modular Likha backend project or reusable library package | Implemented |
| `likha add <pkg>[@ver] [--path <dir>]` | Add and install a Likha package dependency and update `likha.lock` | Implemented |
| `likha remove <pkg>` | Remove a dependency, prune unused packages, and update `likha.lock` | Implemented |
| `likha install [--frozen]` | Reproduce dependencies from `likha.toml` / `likha.lock` with SHA-256 verification | Implemented |
| `likha update [pkg]` | Update dependencies to latest SemVer-compatible versions | Implemented |
| `likha publish [--registry <dir>]` | Validate and publish a Likha library package to the local registry | Implemented |
| `likha run [file.src\|file.lbc]` | Execute `.src` (interpreter), `.lbc` (VM), or project entry from `likha.toml` | Implemented |
| `likha run --vm <file.src>` | Compile and execute `.src` directly on the VM | Implemented |
| `likha check <file.src>` | Run lex, parse, and semantic checks without executing | Implemented |
| `likha test [--vm] [path]` | Discover and execute Likha test files (`*_test.src` / `test_*.src`) | Implemented |
| `likha bench [file.src] [--runs N] [--json]` | Reproducibly profile Interpreter vs VM (debug/release) performance | Implemented |
| `likha fmt [--check] [path]` | Format Likha `.src` files consistently (or verify formatting in CI) | Implemented |
| `likha tokens <file.src>` | Print lexer token stream | Implemented |
| `likha ast <file.src>` | Print parsed AST | Implemented |
| `likha repl` (or `likha`) | Start interactive REPL | Implemented |
| `likha --version` / `--help` | Display version and usage | Implemented |
| `likha build <file.src>` | Compile to `.lbc`, standalone native exe (`--emit exe`), or LLVM IR (`--emit ll`/`llvm-exe`) | Implemented |
| `likha disasm <file.lbc>` | Disassemble `.lbc` (or `.src`) bytecode instructions | Implemented |
| `likha lsp` / `likha-lsp` | Start the Likha Language Server Protocol (LSP) server over stdio | Implemented |
| `likha dap` | Start the Likha Debug Adapter Protocol (DAP) debugger over stdio | Implemented |
| `likha target list` | List available and cross-platform compilation targets | Implemented |
| `likha clean` | Remove generated `.lbc` and `.ll` build artifacts | Implemented |

---

## 5. Development Roadmap

| Version | Milestone | Status |
|---|---|---|
| v0.1.0 | Core lexer, Pratt parser, AST, runtime, interpreter, REPL, diagnostics | Done |
| v0.2.0 | `return`, `elif`, `and`/`or`, `%`, `for..in`, `break`/`continue`, lists, built-ins | Done |
| v0.3.0 | Likha identity, dicts, lambdas, `in`, compound assignments, `try`/`catch`, semantic analysis (`likha check`) | Done |
| v0.4.0 | Compiler foundations: bytecode ISA, compiler, `.lbc` format, `build`, `disasm`, `target list` | Done |
| v0.5.0 | Likha Virtual Machine (`src/vm.rs`, shared `src/runtime.rs`, interpreter parity suite) | Done |
| v0.6.0 | Compiler CLI (`run <.lbc>`, `run --vm`, `clean`) & Windows/Linux/macOS CI | Done |
| v0.7.0 | Native compilation: standalone native executables (`--emit exe`), target triples, & LLVM IR backend (`--emit ll`/`llvm-exe`) | Done |
| v0.8.0 | Modules (`import`), file I/O & system/string built-ins (`read_file`, `write_file`, `args`, `slice`, etc.), & cross-platform GitHub Release workflow | Done |
| v0.9.0 | Native OOP: `class`, `init(self, ...)`, `.` property/method access, bound methods, single inheritance, `super`, & `is_instance` across Interpreter + VM + Native `.exe` | Done |
| v1.0.0 | Stable v1.0.0: Immutable tuples (`()`, `(x,)`, `(a, b)`), tuple/list destructuring (`let (a, b) = ...`, `for (k, v) in ...`), `items`/`enumerate`/`tuple`/`list` built-ins, & finalized language/runtime specification | Done |
| v1.1.0 | Scripting & Backend Stdlib: Namespaced modules (`import "..." as alias`), zero-dep JSON (`json_parse`, `json_stringify`), OS/shell helpers (`cwd`, `list_dir`, `make_dir`, `delete_file`, `time_ms`, `sleep`, `shell`), & built-in HTTP/1.1 server (`http_serve`) across Interpreter + VM + Standalone `.exe` | Done |
| v1.2.0 (Phase 1) | Native SQLite Database Connectivity: `import database` native module, triple-quoted multiline SQL (`"""..."""`), bundled `rusqlite`, parameterized `db.execute` / `db.query` / `db.query_one`, transactions (`begin`/`commit`/`rollback`), & `Value::NativeBoundMethod` across Interpreter + VM + Standalone `.exe` | Done |
| v1.2.0 (Phase 2) | HTTP Backend Framework: `import http` native module (`http.create_server()`, `http.json/text/html/response`), `GET`/`POST`/`PUT`/`PATCH`/`DELETE` routing, `:param` route extraction, auto-JSON `req["json"]`, CORS, & 404/405/500 handling across Interpreter + VM + Standalone `.exe` | Done |
| v1.2.0 (Phase 3) | Database-Driven REST API: Full modular Student Management REST API (`examples/student_api/`) written 100% in Likha (`import http` + `import database`), parameterized SQLite CRUD repository, request validation, & end-to-end Interpreter/VM/standalone `.exe` tests | Done |
| v1.2.0 (Phase 4 & 5) | Backend Project Tooling & Complete App: `likha init [project-name]` scaffolder (`src/project.rs`), `likha.toml` manifest-aware `check` / `run` / `build`, & complete pure-Likha Student Management backend with web UI | Done |
| v1.3.0 (Phase 6A) | Production Backend Core: HTTP middleware (`app.use`, `app.after`), pure-Rust `import crypto` (SHA-256, HMAC-SHA256, PBKDF2 password hashing, HS256 JWT), transactional SQLite migrations (`db.migrate`), & built-in HTTP/1.1 client (`http.get`/`post`/`request`) | Done |
| v1.3.0 (Phase 6B) | SDK Distribution & Ecosystem: Windows/Unix one-line installers (`scripts/install.ps1`, `scripts/install.sh`), VS Code `.src` syntax & snippets extension (`editors/vscode-likha/`), & multi-stage `Dockerfile` cloud deployment templates (also scaffolded by `likha init`) | Done |
| v1.4.0 (Milestone 1) | Language Server Protocol (LSP): zero-dependency Rust LSP 3.17 server (`src/lsp/`, `likha lsp` + standalone `likha-lsp` binary) providing real-time diagnostics, context-aware autocomplete, hover docs, cross-file go-to-definition, & signature help, integrated directly into `editors/vscode-likha/` | Done |
| v1.5.0 (Milestone 2) | Developer Experience & Tooling: source code formatter (`src/formatter.rs`, `likha fmt [--check]`, LSP `textDocument/formatting`), "Did you mean?" Levenshtein diagnostics (`diagnostic.rs`, `sema.rs`, `runtime.rs`), Debug Adapter Protocol foundation (`src/dap.rs`, `likha dap`, VS Code F5 debugging), richer VS Code snippets & syntax highlighting, automated Node.js extension tests, & zero-npm VSIX packager (`scripts/package-vsix.ps1`) | Done |
| v1.6.0 (Milestone 3) | Package & Module Ecosystem: `likha.toml` `[dependencies]` + `likha` compatibility rules (`src/project.rs`), SemVer resolver, transitive dependency/conflict/cycle checks, local cache & registry, deterministic `likha.lock` with SHA-256 integrity verification (`src/package.rs`), `likha add`/`remove`/`install`/`update`/`publish`/`init --lib`, & transparent package `import` across Interpreter, VM, standalone `.exe`, and LSP | Done |
| v1.7.0 (Milestone 4) | Runtime & Backend Hardening: bounded multi-threaded HTTP socket I/O (`src/http.rs`), `413`/`431`/`408`/`503` protections, security headers, CRLF header sanitization, graceful `app.stop()`, hardened JWT (`exp`/`nbf`/empty-secret) & `crypto.constant_time_eq` (`src/crypto.rs`), `env_load`/`env_require` secrets helpers, SQLite WAL + busy-timeout + checkpoint + atomic migrations (`src/database.rs`), structured `import logging` with automatic secret redaction (`src/logging.rs`), & `DEPLOYMENT.md` TLS/production guide | Done |
| v1.8.0 (Milestone 5) | Standard Library Expansion: `import datetime` (UTC timestamps, ISO-8601 parse/format, calendar parts, arithmetic), `import path` (cross-platform path join/normalize/inspect), `import collections` (`unique`, `sort`, `reverse`, `flatten`, `chunk`, `zip`, `counter`, `merge`, set ops), `import testing` + `likha test [--vm]` CLI test runner, expanded `http.put`/`patch`/`delete` client, & `db.scalar()`/`db.tables()` helpers across Interpreter, VM, standalone `.exe`, and LSP | Done |
| v1.9.0 (Milestone 6) | Performance & Compatibility: VM superinstructions (`AddLocalConst`, `SubLocal`, `LoadLocalSubConst`) across `bytecode.rs`/`compiler.rs`/`vm.rs`, expanded LLVM IR coverage (`for..in range`, `abs`/`min`/`max`, `len(str)`, string `==`/`!=`), reproducible `likha bench [--runs N] [--json]` profiler, & `COMPATIBILITY.md` backend/memory guide | Done |
| v2.0.0 (Milestone 7) | Stable Ecosystem Release: authoritative `LANGUAGE_SPEC.md`, `docs/` (`GETTING_STARTED.md`, `CLI.md`, `STDLIB.md`, `BACKEND_TUTORIAL.md`), `CONTRIBUTING.md`, `CHANGELOG.md`, `RELEASE_PROCESS.md`, VS Code extension `v2.0.0`, & automated doc-example verification tests | Done |
