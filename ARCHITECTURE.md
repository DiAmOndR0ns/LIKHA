# LIKHA — Compiler Architecture and Cross-Platform Development Blueprint

**Project:** Likha Programming Language  
**Current Version:** v0.6.0  
**Implementation Language:** Rust  
**Language Type:** Dynamically typed, general-purpose programming language  
**Execution Model:** Dual engine — Tree-walk interpreter (`src/interpreter.rs`) & Stack Bytecode VM (`src/vm.rs`)  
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
              └─▶ 7. Native Backend (LLVM → PE/ELF/Mach-O)                        [Next — v0.7.0+]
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
| `likha run <file.src\|file.lbc>` | Execute `.src` (interpreter) or `.lbc` (VM) | Implemented |
| `likha run --vm <file.src>` | Compile and execute `.src` directly on the VM | Implemented |
| `likha check <file.src>` | Run lex, parse, and semantic checks without executing | Implemented |
| `likha tokens <file.src>` | Print lexer token stream | Implemented |
| `likha ast <file.src>` | Print parsed AST | Implemented |
| `likha repl` (or `likha`) | Start interactive REPL | Implemented |
| `likha --version` / `--help` | Display version and usage | Implemented |
| `likha build <file.src>` | Compile to `.lbc` bytecode (`-o`, `--release`) | Implemented |
| `likha disasm <file.lbc>` | Disassemble `.lbc` (or `.src`) bytecode instructions | Implemented |
| `likha target list` | List available and planned compilation targets | Implemented |
| `likha clean` | Remove generated `.lbc` bytecode artifacts | Implemented |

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
| v0.7.0 | Native backend (initial LLVM integration) | Next |
| v0.8.0 | Cross-platform compilation (Windows, Linux, macOS + CI matrix) | Planned |
| v1.0.0 | Stable language, bytecode, and runtime specification | Planned |
