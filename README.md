# Likha Programming Language

**Write once. Build anywhere.**

Likha (*from the Filipino word for creation*) is a Python-inspired, dynamically typed general-purpose programming language implemented in Rust.

## Requirements

- Rust stable toolchain
- Cargo

## Usage

```bash
# Run the test suite
cargo test

# Validate a .src file without executing it (lex + parse + semantic analysis)
cargo run -- check examples/v03_demo.src

# Execute a .src file
cargo run -- run examples/hello.src
cargo run -- run examples/demo.src
cargo run -- run examples/v02_demo.src
cargo run -- run examples/v03_demo.src

# Start the interactive REPL
cargo run
# or
cargo run -- repl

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

## Implemented v0.6.0 Features

- **Lexer (`token.rs`, `lexer.rs`):** keywords (`let`, `fn`, `return`, `if`, `elif`, `else`, `while`, `for`, `in`, `break`, `continue`, `try`, `catch`, `and`, `or`, `true`, `false`, `null`, `print`), identifiers, numbers (`f64`), single/double-quoted strings with escapes, comments (`#`), operators (`+`, `-`, `*`, `/`, `%`, `+=`, `-=`, `*=`, `/=`, `%=`, comparisons, equality, `!`), multiline `(...)`/`[...]`/`{...}`, Windows CRLF normalization, and Python-style `Indent`/`Dedent` tracking.
- **Parser & AST (`ast.rs`, `parser.rs`):** recursive descent for statements/blocks (`elif`, `for..in`, `return`, `break`, `continue`, `try`/`catch`, compound and index assignments), Pratt parsing for expressions, short-circuiting `and`/`or`, `in` membership, list and dict literals, inline lambdas (`fn(x): expr`), indexing, function calls, source line/column spans on every node, and synchronized multi-error recovery.
- **Semantic Analysis (`sema.rs`):** static scope/name resolution, undefined variable checks, control-flow validation (`return`/`break`/`continue`), and known-function/built-in arity checks via `likha check`.
- **Bytecode Compiler & `.lbc` Format (`bytecode.rs`, `compiler.rs`):** stack-based bytecode ISA, lexical upvalue closure compilation, `--release` constant folding, binary `.lbc` encoding/decoding (`LKBC` magic header + version + validator), `likha build`, `likha disasm`, and `likha target list`.
- **Likha Virtual Machine & Shared Runtime (`vm.rs`, `runtime.rs`, `value.rs`):** stack-based VM executing `.lbc` bytecode with call frames, open/closed upvalues, cross-frame `try`/`catch` unwinding, and differential parity against the tree-walk interpreter (`likha run <.lbc>`, `likha run --vm <.src>`, `likha clean`).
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
