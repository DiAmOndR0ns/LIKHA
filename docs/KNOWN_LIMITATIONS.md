# Likha Known Limitations & Real-World Findings (`v2.1`)

This document tracks confirmed limitations, behavioral boundaries, and practical notes discovered during **Likha v2.1** real-world application validation, compatibility auditing, and stress testing.

---

## 1. Syntax & Language Ergonomics

- **Single-expression inline lambdas only:** Inline `fn(x): expr` accepts a single expression body. Multi-statement callbacks (such as HTTP route handlers or complex predicates) must be declared as named functions (`fn handler(req): ...`) and passed by reference.
- **No trailing commas in function call argument lists:** List literals (`[1, 2,]`) and dictionary literals (`{"a": 1,}`) allow trailing commas, whereas function call argument lists (`foo(a, b)`) do not.
- **Superclass must be a local identifier:** `class Child(Parent):` requires `Parent` to be an identifier bound in the current scope rather than a dotted attribute expression (`class Child(mod.Parent):`). When inheriting across modules, import the module without an alias or bind `let Parent = mod.Parent` first.
- **No `pass` keyword:** Empty blocks (such as a no-op `catch` handler) must contain at least one statement (e.g., `let _ignored = err`).
- **No default parameter values or variadic user functions:** User-defined functions (`fn f(a, b):`) take fixed positional arity. Callers pass `null` for optional fields or use a dictionary options parameter.
- **No `async` / `await`:** Execution is synchronous. The HTTP server (`import http`) achieves request concurrency internally via a bounded Rust thread pool for socket I/O while executing Likha route handlers safely.

---

## 2. CLI & Runtime Notes

- **Passing script arguments with `likha run`:** Use `--` to separate Likha CLI flags from script arguments:
  ```bash
  likha run src/main.src -- add "Ship v2.1" high
  likha run --vm --release -- add "Ship v2.1" high
  ```
  Both Interpreter, VM, and standalone executables (`--emit exe`) then receive the identical list from `args()`.
- **No process exit-code builtin:** Likha scripts currently cannot directly set a custom non-zero exit code without raising an uncaught runtime error; CLI apps report validation errors cleanly on stdout/stderr and return from `main()`.
- **Call-depth limit (`MAX_CALL_DEPTH = 64`):** Both the Tree-Walk Interpreter and the Stack Bytecode VM enforce the exact same nested call-depth limit (`64` frames, safe even on unoptimized Windows debug stacks) with identical error messages for recursive functions, methods, and constructors (harmonized in v2.1 Milestone 2). Deeper recursion should be converted to iterative loops.
- **Cooperative interruption & step limits:** Both `Interpreter` and `Vm` support `set_interrupt_flag(Some(Arc<AtomicBool>))` and `set_max_steps(Some(u64))` for safely interrupting infinite loops. Interruption and step-limit errors are uncatchable so user `try ... catch` blocks cannot defeat host cancellation.
- **Parser nesting depth (`MAX_EXPR_DEPTH = 64`, `MAX_BLOCK_DEPTH = 64`):** Deeply nested expressions (such as 65+ nested parentheses, lists, or unary operators) and deeply nested indented blocks (65+ levels) are rejected with clean syntax errors to prevent native stack overflow (enforced in v2.1 Milestone 3).
- **Numeric literal range:** Numeric literals are IEEE-754 64-bit floats (`f64`). Literals that overflow finite `f64` range (above ~1.79769e308) are rejected at lex time rather than silently turning into `inf`.

---

## 3. Backends & Ecosystem

- **LLVM IR backend (`--emit ll`) scope:** Supports numeric arithmetic, control flow (`if`/`elif`/`else`, `while`, `for ... in range(...)`), user functions, recursion, `abs`/`min`/`max`, `len(str)`, and string equality (`==`/`!=`). Dynamic features (lists, dicts, tuples, classes, closures, `try/catch`, native modules) require the Bytecode VM or Standalone Native Executable (`--emit exe`).
- **Database drivers:** Only bundled **SQLite 3** (`sqlite://...`) is officially supported. PostgreSQL/MySQL drivers are outside v2.1 scope.
- **Package registry:** `likha publish` and `likha add` operate against the local filesystem registry (`~/.likha/registry/`) and path dependencies (`{ path = "..." }`). Remote HTTP package registries are not yet implemented.
- **TLS / HTTPS:** `import http` serves plain HTTP/1.1; production deployments should terminate TLS behind a reverse proxy (Caddy, Nginx, Envoy) as documented in `DEPLOYMENT.md`.
