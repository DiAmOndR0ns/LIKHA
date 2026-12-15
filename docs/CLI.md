# Likha CLI & Project Reference (`v2.0.0`)

## 1. Command Overview

| Command | Purpose |
|---|---|
| `likha` / `likha repl` | Start the interactive multi-line REPL (`:help`, `:reset`, `:exit`) |
| `likha init [name]` | Scaffold a modular SQLite + HTTP REST backend project (`likha.toml`, `src/`, `config/`, `data/`, `public/`, `Dockerfile`) |
| `likha init --lib [name]` | Scaffold a reusable Likha library package (`entry = "src/lib.src"`) |
| `likha run [file.src\|file.lbc]` | Run source (Interpreter), bytecode (VM), or project entry from `likha.toml` |
| `likha run --vm [--release] [file.src]` | Compile and execute on the Stack Bytecode VM |
| `likha check [file.src]` | Run lex, parse, import resolution, and semantic analysis |
| `likha test [--vm] [file.src\|dir]` | Discover and run `*_test.src` / `test_*.src` test files |
| `likha fmt [--check] [file.src\|dir]` | Format `.src` files (4-space canonical style); `--check` exits 1 on diff |
| `likha bench [file.src] [--runs N] [--json]` | Profile Interpreter vs VM (debug/release) median timings and speedup |
| `likha build [file.src] [options]` | Compile to `.lbc`, standalone native exe (`--emit exe`), or LLVM IR (`--emit ll`/`llvm-exe`) |
| `likha disasm <file.lbc\|file.src>` | Print human-readable bytecode instructions and constant pools |
| `likha target list` | List supported bytecode and cross-platform native target triples |
| `likha clean` | Remove generated `.lbc` and `.ll` artifacts in the current directory |
| `likha add <pkg>[@ver] [--path <dir>]` | Add and install a dependency, updating `likha.toml` and `likha.lock` |
| `likha remove <pkg>` | Remove a dependency, prune unused packages, and update `likha.lock` |
| `likha install [--frozen]` | Reproduce dependencies from `likha.toml` / `likha.lock` with SHA-256 verification |
| `likha update [pkg]` | Upgrade dependencies to latest SemVer-compatible versions |
| `likha publish [--registry <dir>]` | Validate and publish the current library to the local registry |
| `likha lsp` / `likha-lsp` | Start the Language Server Protocol (LSP 3.17) server over stdio |
| `likha dap` | Start the Debug Adapter Protocol (DAP) debugger over stdio |
| `likha tokens <file.src>` / `likha ast <file.src>` | Inspect lexer tokens or parsed AST |

---

## 2. Project Manifest (`likha.toml`)

```toml
[package]
name = "student-api"
version = "1.0.0"
entry = "src/main.src"
likha = "^2.0.0"

[server]
host = "127.0.0.1"
port = 8080

[database]
uri = "sqlite://data/student_api.db"

[dependencies]
core_math = "^1.0.0"
local_utils = { path = "../local_utils" }
```

### Lockfile & Local Cache
- `likha.lock` pins exact versions, sources, entry paths, transitive dependency graphs, and cross-platform `sha256:` content digests. Commit `likha.lock` to version control; keep `.likha/` ignored.
- Cached packages live in `~/.likha/cache/packages/<name>/<version>/` (overrideable with `LIKHA_HOME`).
- Local registry lives in `~/.likha/registry/<name>/<version>/` (overrideable with `LIKHA_REGISTRY` or `--registry <dir>`).
- Use `likha install --frozen` in CI/Docker to enforce strict lockfile & integrity verification.

---

## 3. Build Options (`likha build`)

- `--emit lbc` (default): Portable Likha bytecode (`.lbc`)
- `--emit exe`: Self-contained native executable bundling bytecode + Likha VM + installed packages
- `--emit ll`: Target-aware LLVM IR (`.ll`)
- `--emit llvm-exe`: Invoke `clang` on emitted LLVM IR to produce a native binary
- `--target <triple>`: Target triple (`x86_64-pc-windows-msvc`, `x86_64-unknown-linux-gnu`, `aarch64-apple-darwin`, `x86_64-apple-darwin`, `lbc-vm`)
- `--release`: Enable constant folding, dead-code elimination, jump threading, and VM superinstructions
- `-o <path>`: Output file path
