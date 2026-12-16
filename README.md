# Likha Programming Language (`v2.1.0`)

**Write once. Build anywhere.**

Likha (*from the Filipino word for creation*) is a Python-inspired, dynamically typed general-purpose and backend programming language implemented in Rust — featuring a Tree-Walk Interpreter, a ~9x-faster Stack Bytecode VM, Standalone Native Executables (`--emit exe`), LLVM IR codegen, bundled SQLite & hardened HTTP/1.1 servers, a SemVer package manager, and a full VS Code IDE extension (LSP + DAP + formatter).

---

## Quick Start

```bash
# Install `likha` and `likha-lsp` globally from source
cargo install --path .

# Run a script on the Interpreter or Bytecode VM
likha run examples/hello.src
likha run --vm --release examples/v03_demo.src

# Validate, format, test, and benchmark
likha check examples/v03_demo.src
likha fmt --check examples/hello.src
likha test
likha bench examples/benchmark.src --runs 5

# Compile to a standalone native executable (zero runtime dependencies!)
likha build examples/v03_demo.src --emit exe --release -o v03_demo.exe
./v03_demo.exe

# Scaffold and run a full SQLite + REST backend API project
likha init my-api
cd my-api
likha run --vm --release
```

### VS Code Extension (LSP + Formatting + F5 Debugging)

```powershell
powershell -ExecutionPolicy Bypass -File scripts\package-vsix.ps1
code --install-extension dist\likha-lang-2.1.0.vsix
```

---

## Documentation Hub

| Document | Contents |
|---|---|
| [docs/GETTING_STARTED.md](docs/GETTING_STARTED.md) | 5-minute installation, first program, tests, and standalone binary |
| [LANGUAGE_SPEC.md](LANGUAGE_SPEC.md) | Authoritative Likha v2.0.0 language & runtime specification |
| [docs/CLI.md](docs/CLI.md) | Full CLI, `likha.toml`, `likha.lock`, and package manager reference |
| [docs/STDLIB.md](docs/STDLIB.md) | All 43 global built-ins and 8 native standard-library modules |
| [docs/BACKEND_TUTORIAL.md](docs/BACKEND_TUTORIAL.md) | Step-by-step guide to building a secured SQLite + REST API in Likha |
| [DEPLOYMENT.md](DEPLOYMENT.md) | Production hardening, Caddy/Nginx TLS termination, secrets & Docker |
| [COMPATIBILITY.md](COMPATIBILITY.md) | Execution backend matrix, benchmarking, memory model & target triples |
| [ARCHITECTURE.md](ARCHITECTURE.md) | Compiler architecture & complete v0.1 → v2.0 roadmap |
| [CONTRIBUTING.md](CONTRIBUTING.md) | Contributor setup, engineering principles & PR checklist |
| [CHANGELOG.md](CHANGELOG.md) | Full release history |
| [docs/KNOWN_LIMITATIONS.md](docs/KNOWN_LIMITATIONS.md) | Documented language, runtime & backend limitations |
| [docs/PERFORMANCE_REPORT.md](docs/PERFORMANCE_REPORT.md) | 10-workload benchmark suite, methodology & optimization roadmap |
| [docs/SECURITY_ASSESSMENT.md](docs/SECURITY_ASSESSMENT.md) | Security review findings, mitigations & dependency audit |
| [docs/INSTALL_VALIDATION.md](docs/INSTALL_VALIDATION.md) | Clean installation & first-time developer verification guide |

---

## Key Capabilities (`v2.1.0`)

- **Expressive Python-Inspired Core:** 4-space indentation blocks, dynamic typing, lists, immutable tuples, insertion-ordered dicts, destructuring (`let (a, b) = ...`, `for (k, v) in ...`), closures, single-inheritance OOP (`class`, `super`, bound methods), `try`/`catch`, triple-quoted multiline strings/SQL, and namespaced imports (`import "..." as alias`).
- **Multi-Backend Execution:** Tree-Walk Interpreter (`src/interpreter.rs`), optimizing Stack Bytecode VM (`src/compiler.rs`, `src/vm.rs`, ~9x faster via constant folding, dead-code elimination, and superinstructions), Standalone Native Executables (`--emit exe`), and cross-platform LLVM IR (`--emit ll`).
- **8 Built-In Native Modules:** `database` (bundled SQLite 3 + WAL + migrations), `http` (concurrent hardened HTTP/1.1 router + client), `crypto` (SHA-256, HMAC, PBKDF2, HS256 JWT), `logging` (JSON/text with secret redaction), `datetime`, `path`, `collections`, and `testing` (`likha test`).
- **Package & Module Ecosystem:** `likha.toml` `[dependencies]`, SemVer resolution, transitive conflict & cycle detection, local cache & registry, deterministic `likha.lock` with SHA-256 integrity checks (`likha add`, `remove`, `install --frozen`, `update`, `publish`, `init --lib`).
- **First-Class Editor & DX Tooling:** zero-dependency LSP 3.17 (`likha lsp` / `likha-lsp`), Debug Adapter Protocol (`likha dap` for VS Code `F5`), canonical formatter (`likha fmt`), *"Did you mean?"* diagnostics, and zero-npm `.vsix` packaging.

---

## Examples

- `examples/hello.src` — Introductory syntax
- `examples/v02_demo.src` / `examples/v03_demo.src` — Control flow, dicts, lambdas, `try`/`catch`
- `examples/v08_modules_demo.src` — Multi-file module imports
- `examples/v09_oop_bst_demo.src` — OOP & Binary Search Tree
- `examples/v10_algorithms_demo.src` — Tuples, destructuring & Graph BFS
- `examples/v11_scripting_demo.src` / `examples/v11_backend_api.src` — Scripting & REST backend
- `examples/student_api/` — Complete full-stack SQLite + REST + Web UI app written 100% in Likha
- `examples/task_manager/` — Real-world CLI task manager with local package dependency, OOP, closures & JSON storage
- `examples/student_manager/` — Real-world SQLite CLI with migrations, atomic transactions & JSON export
- `examples/benchmark.src` & `examples/benchmarks/` — 10-workload performance benchmark suite (`likha bench --suite`)
