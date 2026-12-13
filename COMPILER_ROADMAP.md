# LIKHA — Compiler Architecture and Cross-Platform Development Blueprint

**Project:** Likha Programming Language  
**Current Version:** v0.2.0  
**Implementation Language:** Rust  
**Language Type:** Dynamically typed, general-purpose programming language  
**Execution Model:** Tree-walk interpreter (current implementation)  
**Source File Extension:** `.src`  
**Compiled Bytecode Extension:** `.lbc` (proposed)

## 1. Project Vision

Likha is a Filipino-inspired, general-purpose programming language whose name comes from the Filipino word *likha*, meaning creation.

The project aims to develop an independent programming language with its own syntax, runtime, compiler, and execution environment.

The long-term objective is to make Likha cross-platform, supporting:

- Windows
- Linux
- macOS

Likha should eventually support both interpreted execution and compilation into standalone native executables.

**Core vision: Write once. Build anywhere.**

## 2. Current Implementation (v0.2.0)

Likha currently has a Rust-based tree-walk interpreter.

Implemented features include:

### Lexer and Parser
- Variables and identifiers
- Keywords and operators
- Indentation and dedentation
- Comments and multiline expressions
- Conditional statements
- `elif` chains
- `while` loops
- `for ... in` loops
- Function definitions and calls
- Return statements
- Break and continue
- Logical operators (`and`, `or`)
- Arithmetic modulo operator (`%`)
- List literals and indexing
- Index assignment

### Runtime and Interpreter
- Dynamically typed values
- Numbers, strings, booleans, and null
- Mutable lists
- List concatenation
- String and list indexing
- Negative indexing
- Nested index assignment
- Closures and recursion
- Return-value propagation
- Loop control-flow handling
- Short-circuit logical evaluation

### Built-in Functions
- `len(x)`
- `str(x)`
- `num(x)`
- `type_of(x)`
- `range(...)`
- `push(list, item)`
- `pop(list)`
- `input([prompt])`

### REPL and CLI
- Interactive REPL
- `run`
- `tokens`
- `ast`

### Testing
The latest reported verification:
- `cargo check --tests`: 0 errors and 0 warnings
- `cargo test`: 52 passed, 0 failed
- Successfully executed the v0.2 demonstration program.

## 3. Proposed Compiler Architecture

The compiler should follow a modular, platform-independent architecture.

### Compilation Pipeline

1. Source Code
2. Lexer
3. Parser
4. Abstract Syntax Tree (AST)
5. Semantic Analysis
6. Intermediate Representation (IR)
7. Compiler Backend
8. Output Generation

The frontend should remain independent of the operating system and target architecture.

### A. Frontend

Reuse the existing lexer, parser, and AST implementation.

Introduce a semantic analysis stage responsible for:
- Name resolution
- Scope validation
- Variable and function checks
- Function call validation where applicable
- Static diagnostics
- Source-location tracking

Because Likha is dynamically typed, semantic analysis should not unnecessarily impose static type restrictions.

### B. Intermediate Representation (IR)

Develop a platform-independent intermediate representation.

The IR should describe program operations independently of the final execution target.

For example, the following Likha program:

```python
let x = 10
let y = 20
print(x + y)
```

Could eventually translate into a simplified instruction sequence:

```text
LOAD_CONST 10
STORE_LOCAL 0
LOAD_CONST 20
STORE_LOCAL 1
LOAD_LOCAL 0
LOAD_LOCAL 1
ADD
CALL_BUILTIN print, 1
```

This is illustrative and not a finalized instruction specification.

The IR should support:
- Constants
- Variables and scopes
- Arithmetic and logical operations
- Conditional jumps
- Loops
- Function definitions and calls
- Closures
- Return operations
- Lists and indexing
- Built-in functions
- Runtime error information

### C. Bytecode Compiler

The first compiler backend should generate Likha bytecode.

Proposed output:

```text
hello.lbc
```

The bytecode format should define:
- Instruction encoding
- Constant pools
- Function metadata
- Local variable representation
- Jump offsets
- Source-location metadata
- Bytecode versioning
- Validation rules

Bytecode should be portable between compatible Likha virtual machines.

### D. Likha Virtual Machine (VM)

Implement a custom virtual machine in Rust.

Responsibilities:

- Execute Likha bytecode.
- Manage operand stacks and call frames.
- Handle function calls and recursion.
- Support closures.
- Manage runtime values.
- Support mutable lists.
- Execute built-in functions.
- Handle runtime errors.
- Preserve source locations for diagnostics.

The existing tree-walk interpreter should remain operational while the VM is developed.

Both execution engines should follow the same language semantics.

### E. Native Compilation Backend

After the bytecode compiler and VM are stable, introduce native compilation.

Recommended technology: LLVM.

LLVM can provide:
- Intermediate code generation infrastructure
- Machine-code generation
- Target architecture support
- Optimization passes
- Native executable generation

Likha should remain responsible for its own language semantics, runtime, and integration with generated code.

The native backend should eventually generate:

- Windows PE executables (`.exe`)
- Linux ELF executables
- macOS Mach-O executables

Cross-compilation will require appropriate target toolchains, system libraries, and platform SDKs. macOS distribution may additionally require code signing and notarization.

## 4. Proposed Project Structure

Gradually organize the existing Rust project into a Cargo workspace.

```text
likha/
│
├── Cargo.toml
│
├── crates/
│   ├── likha-cli/
│   ├── likha-lexer/
│   ├── likha-parser/
│   ├── likha-ast/
│   ├── likha-runtime/
│   ├── likha-interpreter/
│   ├── likha-ir/
│   ├── likha-bytecode/
│   ├── likha-vm/
│   └── likha-compiler/
│
├── examples/
│   ├── hello.src
│   └── v02_demo.src
│
├── tests/
│
├── README.md
└── LANGUAGE_SPEC.md
```

Module responsibilities:

- `likha-cli`: Command-line interface.
- `likha-lexer`: Tokenization.
- `likha-parser`: Parsing and AST construction.
- `likha-ast`: AST definitions.
- `likha-runtime`: Runtime values, built-ins, and memory management.
- `likha-interpreter`: Existing tree-walk interpreter.
- `likha-ir`: Intermediate representation.
- `likha-bytecode`: Bytecode definitions and encoding.
- `likha-vm`: Bytecode execution engine.
- `likha-compiler`: Compilation pipeline and code-generation backends.

This structure is a proposed destination, not a requirement to immediately split the existing project into separate crates. Preserve working functionality and refactor incrementally.

## 5. Proposed CLI Design

Likha should have a consistent and developer-friendly CLI.

### Development Commands

```bash
likha run main.src
likha check main.src
likha tokens main.src
likha ast main.src
likha repl
```

Descriptions:

- `run`: Interpret and execute a source file.
- `check`: Validate source code without executing it.
- `tokens`: Display lexer output.
- `ast`: Display the parsed AST.
- `repl`: Launch the interactive environment.

### Compiler Commands

```bash
likha build main.src
likha build main.src --release
likha build main.src -o output
likha disasm main.lbc
likha target list
```

Descriptions:

- `build`: Compile a source file.
- `--release`: Enable compiler optimizations where supported.
- `-o`: Specify the output filename or path.
- `disasm`: Display bytecode instructions.
- `target list`: Display supported compilation targets.

### Future Native Compilation Commands

```bash
likha build hello.src --target x86_64-pc-windows-msvc --emit exe

likha build hello.src --target x86_64-unknown-linux-gnu --emit exe

likha build hello.src --target aarch64-apple-darwin --emit exe
```

These commands represent the intended future interface. They should only become available when the corresponding backend and target toolchains are implemented.

### Additional Utility Commands

```bash
likha clean
likha --version
likha --help
```

## 6. Cross-Platform Strategy

### Windows
Initial development and validation environment.

Initial target:
- `x86_64-pc-windows-msvc`

Expected native output:
- Windows PE executable (`.exe`)

### Linux
Introduce Linux support after the bytecode VM is stable.

Initial target:
- `x86_64-unknown-linux-gnu`

Expected native output:
- ELF executable

### macOS
Introduce macOS support with both Apple Silicon and Intel architectures where practical.

Targets:
- `aarch64-apple-darwin`
- `x86_64-apple-darwin`

Expected native output:
- Mach-O executable

### Automated Testing

Use GitHub Actions to test the language and runtime on:

- Windows
- Ubuntu Linux
- macOS

Automated tests should cover:
- Lexer and parser behavior
- Interpreter behavior
- Bytecode generation
- VM execution
- Runtime consistency
- CLI behavior
- Native backend output once available

## 7. Runtime Architecture

Likha needs a shared runtime that can support both interpreted and compiled programs.

It should handle:

- Runtime value representation
- Strings and lists
- Mutable values
- Function calls
- Closures
- Built-in functions
- Runtime errors
- Memory management

The runtime must preserve consistent language behavior regardless of execution engine.

Do not immediately commit to a garbage collector. First establish the language's ownership, reference, mutation, and lifetime semantics.

The existing `Rc<RefCell<Vec<Value>>>` list representation is suitable for the current single-threaded implementation, but its long-term memory-management implications should be evaluated as the language grows.

## 8. Proposed Development Roadmap

| Version | Milestone | Main Objective |
|---|---|---|
| v0.2.0 | Interpreter | Current implemented version |
| v0.3.0 | Language improvements | Dictionaries, error handling, modules |
| v0.4.0 | Compiler foundations | IR and bytecode specification |
| v0.5.0 | Virtual machine | Execute `.lbc` files |
| v0.6.0 | Compiler CLI | Build, check, and disassembly commands |
| v0.7.0 | Native backend | Initial LLVM integration |
| v0.8.0 | Cross-platform compilation | Windows, Linux, and macOS targets |
| v1.0.0 | Stable release | Stable language and runtime specification |

These milestones are tentative and should be adjusted based on implementation progress and testing.

## 9. Initial Implementation Priorities

Before developing the compiler, establish the following:

1. Inspect the existing Likha v0.2.0 source code.
2. Document the current language grammar and runtime semantics.
3. Identify shared components between the interpreter and compiler.
4. Define the intermediate representation.
5. Design the bytecode instruction set.
6. Define the runtime representation for values, functions, and closures.
7. Create bytecode serialization and validation.
8. Implement the virtual machine.
9. Integrate compilation commands into the CLI.
10. Introduce LLVM and native compilation after the VM is stable.

Do not replace the working interpreter with the compiler. Keep both execution paths available.

## 10. Long-Term Project Identity

**LIKHA**

A Filipino-inspired, general-purpose, dynamically typed programming language implemented in Rust.

Its long-term identity should be built around:

- Independent language design
- Readable syntax
- A custom runtime
- Interpreted and compiled execution
- Cross-platform compatibility
- A modular compiler architecture
- A growing developer ecosystem

**Project motto:**

"Write once. Build anywhere."

**Final objective:** Build Likha into a reliable, cross-platform programming language with its own interpreter, bytecode virtual machine, compiler, and native executable generation capabilities.