# Likha — Authoritative Language Specification

**Version:** 2.0.0  
**Motto:** *Write once. Build anywhere.*  
**Implementation:** Rust (Tree-Walk Interpreter, Stack Bytecode VM, Standalone Native Executables, LLVM IR Backend)  
**Source Extension:** `.src`  
**Bytecode Extension:** `.lbc`

Likha (*from the Filipino word for creation*) is a dynamically typed, Python-inspired, general-purpose and backend programming language engineered for clarity, portability, and single-binary deployment across Windows, Linux, and macOS.

---

## 1. Lexical Structure

### 1.1 Line Endings & Indentation
- Both Unix LF (`\n`) and Windows CRLF (`\r\n`) line endings are normalized identically.
- Blocks are delimited by `:` followed by increased indentation (`Indent`) and closed on dedentation (`Dedent`). Canonical formatting (`likha fmt`) uses **4 spaces** per indent level.
- Newlines and indentation changes inside `(...)`, `[...]`, and `{...}` are ignored for multi-line expressions.
- Blank lines and `# ...` comment lines do not affect indentation state.

### 1.2 Keywords
`let`, `fn`, `class`, `super`, `return`, `if`, `elif`, `else`, `while`, `for`, `in`, `break`, `continue`, `try`, `catch`, `import`, `as`, `and`, `or`, `true`, `false`, `null`, `print`

### 1.3 Literals
- **Numbers:** 64-bit IEEE-754 floating-point (`42`, `3.14`).
- **Strings:** Single-quoted (`'hi'`), double-quoted (`"hi"`), and triple-quoted multi-line (`"""..."""` / `'''...'''`). Supported escapes: `\n`, `\t`, `\r`, `\\`, `\"`, `\'`.
- **Booleans:** `true`, `false`.
- **Null:** `null`.

---

## 2. Runtime Types & Truthiness

| Type | Description | Mutability |
|---|---|---|
| `Number` | 64-bit float (`f64`) | Immutable |
| `String` | UTF-8 text | Immutable (in-place buffer append on local `+=`) |
| `Boolean` | `true` / `false` | Immutable |
| `Null` | Absence of value (`null`) | Immutable |
| `List` | Ordered sequence (`[1, 2, 3]`) | Mutable |
| `Tuple` | Fixed sequence (`()`, `(1,)`, `(a, b)`) | Immutable |
| `Dict` | Insertion-ordered string-keyed map (`{"a": 1}`) | Mutable |
| `Function` / `Closure` | First-class lexical functions & lambdas | Immutable |
| `Class` / `Instance` | Single-inheritance classes & objects | Mutable instance fields |
| `Module` | Isolated namespace from native, file, or package `import` | Read-only exports |
| `Database` | Native SQLite handle (`database.connect(...)`) | Stateful handle |
| `HttpServer` | Native HTTP/1.1 router (`http.create_server()`) | Stateful handle |

### Truthiness
Only `false` and `null` are falsy. All other values (including `0`, `""`, `[]`, `{}`) are truthy.

---

## 3. Operators & Precedence (Highest to Lowest)

1. Grouping & literals: `(...)`, `[...]`, `{...}`, `fn(...): expr`
2. Postfix: call `f(x)`, index `a[i]` (negative indexing supported), member access `obj.prop`, `super.method`
3. Unary: `!`, `-`
4. Multiplicative: `*`, `/`, `%`
5. Additive: `+` (numbers, strings, lists), `-`
6. Membership & comparisons: `in`, `<`, `<=`, `>`, `>=`
7. Equality: `==`, `!=`
8. Logical AND: `and` (short-circuiting, returns deciding operand)
9. Logical OR: `or` (short-circuiting, returns deciding operand)

### Assignments (Statements)
- Simple assignment: `x = expr`, `arr[i] = expr`, `obj.prop = expr`
- Compound assignment: `+=`, `-=`, `*=`, `/=`, `%=` on variables, indices, and properties
- Destructuring: `let (a, b) = pair` and `for (k, v) in items(dict):`

---

## 4. Statements & Control Flow

### Variables & Scoping
- `let x = expr` binds `x` in the innermost block/function scope (shadowing outer bindings).
- Reassigning `x = expr` mutates the nearest enclosing binding or errors if undefined.
- Functions capture enclosing variables by reference (true lexical closures).

### Conditionals & Loops
```python
if score >= 90:
    print("A")
elif score >= 80:
    print("B")
else:
    print("C")

for i in range(0, 5):
    if i == 2:
        continue
    if i == 4:
        break
    print(i)
```

### Functions & Lambdas
```python
fn add(a, b):
    return a + b

let double = fn(x): x * 2
```
Named `fn` declarations support recursion and multi-statement bodies. Inline `fn(params): expr` lambdas evaluate a single expression.

### Classes & Inheritance
```python
class Animal:
    fn init(self, name):
        self.name = name

    fn speak(self):
        return self.name + " makes a sound"

class Dog(Animal):
    fn speak(self):
        return super.speak() + " (woof!)"
```

### Error Handling
```python
try:
    let x = 10 / 0
catch err:
    print("Caught: " + str(err))
```

### Modules & Imports
```python
import database                 # Native stdlib module
import http as web              # Aliased native module
import "./helpers.src"          # File import (inlined into scope)
import "./math.src" as math     # Isolated cached singleton Module
import my_pkg                   # Installed package from likha.toml / likha.lock
import my_pkg as mp             # Aliased installed package
```

---

## 5. Semantic Analysis (`likha check`)

Before execution or compilation, `likha check` statically verifies:
- Lexical variable resolution (undefined reads/assignments with *"Did you mean?"* hints)
- Control-flow placement (`return` inside functions; `break`/`continue` inside loops, reset at function boundaries)
- Class receiver (`self`) and `super` validity
- Static arity checks for direct calls to known functions and built-ins

---

## 6. Execution Parity & Compatibility Guarantees

- The Tree-Walk Interpreter, Bytecode VM (`.lbc`), and Standalone Native Executable (`--emit exe`) implement identical language semantics and standard-library behavior.
- See [COMPATIBILITY.md](COMPATIBILITY.md) for the full backend matrix, memory model, and LLVM IR coverage.
- See [docs/STDLIB.md](docs/STDLIB.md) for all 43 global built-ins and 8 native standard-library modules.
- See [docs/CLI.md](docs/CLI.md) for the complete CLI and package manager specification.
