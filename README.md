# Likha Programming Language

**Write once. Build anywhere.**

A programming language born from curiosity, built through experimentation, and shaped by the desire to create.

Core philosophy: Explore what's possible. Build useful things. Keep creating.

## Requirements

- Rust stable toolchain
- Cargo

## Usage

```bash
# Run the test suite
cargo test

# Validate a .src file without executing it (lex + parse + semantic analysis)
cargo run -- check examples/v03_demo.src

# Format Likha source files (or verify formatting with --check)
cargo run -- fmt --check examples/hello.src
cargo run -- fmt examples/hello.src

# Package management (reusable Likha libraries, local registry, cache & SHA-256 lockfile)
cargo run -- init --lib my_math
cargo run -- publish
cargo run -- add my_math
cargo run -- install --frozen
cargo run -- update
cargo run -- remove my_math

# Start the Language Server (LSP) or Debug Adapter (DAP) over stdio
cargo run -- lsp
cargo run -- dap

# Execute a .src file
cargo run -- run examples/hello.src
cargo run -- run examples/demo.src
cargo run -- run examples/v02_demo.src
cargo run -- run examples/v03_demo.src

# Start the interactive REPL
cargo run
# or
cargo run -- repl

# Run the v1.1.0 Scripting demo (namespaced imports, JSON, shell) or Backend REST API
cargo run -- run examples/v11_scripting_demo.src
cargo run -- run examples/v11_backend_api.src
cargo run -- build examples/v11_backend_api.src --emit exe --release -o target/likha_api.exe

# Run the v1.0.0 Graph BFS + Tuples & Destructuring demo (interpreter, VM, or standalone .exe!)
cargo run -- run examples/v10_algorithms_demo.src
cargo run -- build examples/v10_algorithms_demo.src --emit exe --release -o target/v10_algorithms_demo.exe
.\target\v10_algorithms_demo.exe

# Run the OOP + Binary Search Tree demo (interpreter, VM, or standalone native .exe!)
cargo run -- run examples/v09_oop_bst_demo.src
cargo run -- build examples/v09_oop_bst_demo.src --emit exe --release -o target/v09_oop_bst_demo.exe
.\target\v09_oop_bst_demo.exe

# Run the multi-file module demo (interpreter, VM, or standalone native .exe!)
cargo run -- run examples/v08_modules_demo.src
cargo run -- build examples/v08_modules_demo.src --emit exe --release -o target/v08_modules_demo.exe
.\target\v08_modules_demo.exe

# Build a standalone native executable (runs without likha or .src files!)
cargo run -- build examples/v03_demo.src --emit exe --release -o v03_demo.exe
.\v03_demo.exe

# Emit target-aware LLVM IR (.ll) for Windows, Linux, or macOS
cargo run -- build examples/hello.src --emit ll --target x86_64-pc-windows-msvc -o hello.ll

# Compile to portable Likha bytecode (.lbc), disassemble, and execute on the Likha VM
cargo run -- build examples/v03_demo.src --release -o target/v03_demo.lbc
cargo run -- disasm target/v03_demo.lbc
cargo run -- run target/v03_demo.lbc
cargo run -- run --vm examples/v03_demo.src
cargo run -- target list
cargo run -- clean

# Inspect lexer tokens or parsed AST
cargo run -- tokens examples/hello.src
cargo run -- ast examples/hello.src
```

### REPL Commands

- `:help` — show REPL help and multi-line block tips
- `:reset` — clear all variables and functions in the current session
- `:exit` or `:quit` — exit the REPL

## Implemented v1.7.0 Features

- **Runtime & Backend Hardening (`http.rs`, `database.rs`, `crypto.rs`, `logging.rs`, `DEPLOYMENT.md`):** concurrent multi-threaded HTTP socket I/O with bounded backpressure (`503`), request body/header size limits (`413`/`431`), socket read/write timeouts (`408`), security headers (`app.enable_security_headers()`), CRLF header sanitization, graceful shutdown (`app.stop()`), SQLite WAL + 5s `busy_timeout` + `db.checkpoint()` + atomic duplicate-checked migrations, strict JWT (`exp`/`nbf`/non-empty secret) + `crypto.constant_time_eq`, `.env` & secret helpers (`env_load`, `env_require`), and structured JSON/text `import logging` with automatic secret redaction.

## Implemented v1.6.0 Features

- **Package & Module Ecosystem (`package.rs`, `project.rs`, `loader.rs`, `lsp/analysis.rs`):** `likha.toml` `[dependencies]` (SemVer ranges `^`, `~`, `>=`, exact, path deps, registry deps) and `likha` engine compatibility rules, recursive transitive dependency resolution with conflict & cycle detection, local package cache (`~/.likha/cache/packages/`) and local registry (`likha publish`), deterministic `likha.lock` with cross-platform SHA-256 integrity verification, CLI commands (`likha add`, `remove`, `install [--frozen]`, `update`, `publish`, `init --lib`), and seamless `import <pkg> [as alias]` across Interpreter, VM, standalone `.exe`, and VS Code LSP.

- **Formatter, LSP & DAP Tooling (`formatter.rs`, `lsp/`, `dap.rs`, `editors/vscode-likha/`):** canonical 4-space Likha formatter (`likha fmt [--check]` and VS Code `Shift+Alt+F`), zero-dependency LSP 3.17 server (`likha lsp` / `likha-lsp`) with real-time diagnostics, autocomplete, hover docs, go-to-definition, and signature help, Debug Adapter Protocol (`likha dap`) for VS Code `F5` breakpoints/stepping/stack/variables/watch evaluation, "Did you mean?" typo diagnostics across `sema` and `runtime`, automated extension tests (`node editors/vscode-likha/test/extension.test.js`), and zero-npm `.vsix` packaging (`scripts/package-vsix.ps1`).

- **Lexer (`token.rs`, `lexer.rs`):** keywords (`let`, `fn`, `class`, `super`, `return`, `if`, `elif`, `else`, `while`, `for`, `in`, `break`, `continue`, `try`, `catch`, `import`, `as`, `and`, `or`, `true`, `false`, `null`, `print`), identifiers, numbers (`f64`), single/double-quoted strings & triple-quoted multiline strings (`"""..."""`) with escapes, comments (`#`), operators (`+`, `-`, `*`, `/`, `%`, `+=`, `-=`, `*=`, `/=`, `%=`, `.`, comparisons, equality, `!`), multiline `(...)`/`[...]`/`{...}`, Windows CRLF normalization, and Python-style `Indent`/`Dedent` tracking.
- **Parser, AST & Module Loader (`ast.rs`, `parser.rs`, `loader.rs`):** recursive descent for statements/blocks (`class`, `elif`, `for..in`, `let (a, b) = ...` & `for (k, v) in ...` destructuring, `return`, `break`, `continue`, `try`/`catch`, file `import "..." [as alias]`, and native module `import database [as alias]`), Pratt parsing for expressions (`.` property/method/module access, `super.method`, calls, indexing, lambdas, lists, immutable tuples, dicts), transitive module loading with cached singletons & circular import detection, source spans, and multi-error recovery.
- **Semantic Analysis (`sema.rs`):** static scope/name resolution, undefined variable checks, control-flow validation (`return`/`break`/`continue`), class/`super`/receiver validation, destructuring scope checks, and known-function/built-in arity checks via `likha check`.
- **SQLite Database Native Module (`database.rs`):** `import database` backed by bundled `rusqlite` with `database.connect("sqlite://...")`, parameterized `db.execute(sql[, params])`, `db.query(sql[, params])`, `db.query_one(sql[, params])`, `db.begin()` / `db.commit()` / `db.rollback()`, `db.last_insert_id()`, `db.is_open()`, `db.close()`, and `db.path` — working identically across Interpreter, Bytecode VM, REPL, and standalone `.exe` builds.
- **HTTP Backend Native Module (`http.rs`):** `import http` with `http.create_server()`, method routing (`app.get`, `app.post`, `app.put`, `app.patch`, `app.delete`, `app.route`, `app.use` / `app.after` middleware hooks, `app.not_found`, `app.enable_cors`, `app.routes`, `app.start(port_or_addr)`), `:param` route parameters (`req["params"]`), query/header/body/auto-JSON (`req["json"]`), response builders (`http.json`, `http.text`, `http.html`, `http.response`), and a built-in HTTP/1.1 client (`http.get`, `http.post`, `http.request`).
- **Cryptography & Auth Module (`crypto.rs`):** Pure-Rust `import crypto` providing `sha256`, `hmac_sha256`, `random_hex`, salted PBKDF2 password hashing (`hash_password`, `verify_password`), and HS256 JWT authentication (`jwt_sign`, `jwt_verify` with expiration checks), plus transactional SQLite schema migrations (`db.migrate([...])`).
- **Database-Driven REST API & Project Tooling (`project.rs`, `examples/student_api/`):** `likha init <project>` scaffolds a full modular backend (`likha.toml`, `config/database.src`, `src/database.src`, `src/students.src`, `src/routes.src`, `src/main.src`, `public/index.html`, `data/`); `likha check`, `likha run`, and `likha build` auto-discover `likha.toml` when run inside a project directory.
- **OOP, Data Structures, Scripting & Backend Runtime (`value.rs`, `runtime.rs`, `json.rs`, `http.rs`, `interpreter.rs`, `vm.rs`):** first-class classes, single inheritance, `super`, bound methods, immutable tuples, destructuring, isolated module objects (`Value::Module`), zero-dep RFC-8259 JSON (`json_parse`, `json_stringify`), OS/shell scripting (`cwd`, `list_dir`, `make_dir`, `delete_file`, `time_ms`, `sleep`, `shell`), and an embedded HTTP/1.1 server (`http_serve(addr, handler[, max_requests])`) — **41 built-ins total**, with full parity across Interpreter, Bytecode VM, and standalone `.exe` binaries.
- **Bytecode Compiler, Native Executables & LLVM IR (`bytecode.rs`, `compiler.rs`, `target.rs`, `native.rs`, `llvm_ir.rs`):** stack-based bytecode ISA + `.lbc` format + validator + disassembler, `--release` constant folding, standalone native executable bundling (`--emit exe`), target-aware LLVM IR (`--emit ll`/`llvm-exe`), and cross-platform CI + release workflows.
- **Runtime (`value.rs`, `environment.rs`, `interpreter.rs`):** `Number`, `String`, `Boolean`, `Null`, `List`, `Dict` (insertion-ordered), `Function`, and `Builtin` values; lexical scoping with closures (`Rc<RefCell<Environment>>`); return-value unwinding, loop control (`break`/`continue`), `try`/`catch` error recovery, negative indexing, and 16 built-ins (`len`, `str`, `num`, `type_of`, `range`, `push`, `pop`, `input`, `keys`, `values`, `remove`, `split`, `join`, `abs`, `min`, `max`).
- **Diagnostics & REPL (`diagnostic.rs`, `repl.rs`, `main.rs`):** formatted source snippets with `^` carets for lex, parse, semantic, and runtime errors; CLI (`run`, `check`, `repl`, `tokens`, `ast`, `--help`, `--version`); and multi-line interactive REPL.

## Project Layout

```text
src/
  main.rs          CLI entry point (`likha` — run, check, repl, tokens, ast)
  lib.rs           Crate module exports
  token.rs         Token and TokenKind definitions
  lexer.rs         Lexical analyzer & indentation scanner
  ast.rs           Abstract Syntax Tree nodes (Program, Stmt, Expr)
  parser.rs        Recursive descent + Pratt expression parser
  sema.rs          Semantic analyzer (scope, control-flow, and arity validation)
  value.rs         Dynamic runtime Value, FunctionValue, and Builtin
  environment.rs   Lexical scope chain (Rc<RefCell<Environment>>)
  interpreter.rs   Tree-walk evaluator and RuntimeError
  diagnostic.rs    Source-snippet error formatter with ^ carets
  repl.rs          Interactive single-line & multi-line REPL
tests/
  lexer_integration.rs
  parser_integration.rs
  sema_integration.rs
  interpreter_integration.rs
  robustness_integration.rs
  v02_integration.rs
  v03_integration.rs
examples/
  hello.src
  demo.src
  v02_demo.src
  v03_demo.src
ARCHITECTURE.md
LANGUAGE_SPEC.md
```

See [LANGUAGE_SPEC.md](LANGUAGE_SPEC.md) for the language specification and [ARCHITECTURE.md](ARCHITECTURE.md) for the cross-platform compiler & VM blueprint.

## Install Likha SDK

**Windows (PowerShell — from GitHub Releases):**
```powershell
irm https://raw.githubusercontent.com/DiAmOndR0ns/LIKHA/main/scripts/install.ps1 | iex
```

**Linux / macOS:**
```sh
curl -fsSL https://raw.githubusercontent.com/DiAmOndR0ns/LIKHA/main/scripts/install.sh | sh
```

**From source (with Cargo):**
```bat
cargo install --path .
```

## VS Code Extension (`.src` Syntax Highlighting, Snippets & Live LSP)

The VS Code extension connects automatically to `likha lsp` for live error squiggles, context-aware autocomplete (`db.`, `http.`, `crypto.`, imported modules), hover docs, Ctrl+Click go-to-definition, and function signature help — with zero `npm install` required.

Install locally on Windows:
```bat
xcopy /E /I /Y editors\vscode-likha "%USERPROFILE%\.vscode\extensions\likha-lang"
```
Reload VS Code (`Ctrl+Shift+P` → **Developer: Reload Window**) to activate syntax highlighting, live LSP intelligence, and backend snippets (`lhttp`, `ldb`, `lroute`, `lclass`, `ljwt`).

## Deploy with Docker (Railway / Render / Fly.io)

Build and run the standalone compiled Student Management API container:
```bat
docker build -t likha-student-api .
docker run -p 8080:8080 -v likha_data:/app/data likha-student-api
```
Every project created with `likha init <name>` also includes a ready-to-deploy `Dockerfile`.
