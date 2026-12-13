# Likha — Language Specification

**Version:** 0.3.0  
**Implementation:** Rust  
**Execution model:** Tree-walk interpreter (Bytecode VM & LLVM backend planned)  
**Typing:** Dynamic  
**Syntax family:** Python-inspired  
**Purpose:** General-purpose  
**Source extension:** `.src`  
**Bytecode extension (planned):** `.lbc`

Likha (from the Filipino word for *creation*) is designed to be readable, portable, and extensible.

## 1. Design principles

- Readable, indentation-based syntax.
- Minimal punctuation and explicit, consistent rules.
- Dynamic runtime values.
- A small core that can be extended without redesigning the implementation.
- Helpful diagnostics with source line and column information.

## 2. Syntax decisions

### Variables
```python
let name = "Romar"
let age = 22
let active = true
let missing = null
```

`let` introduces a variable. Reassignment uses `name = value`.

### Output
```python
print("Hello, World!")
print(name)
```

### Conditions
```python
if age >= 18:
    print("Adult")
else:
    print("Minor")
```

### Loops
```python
let count = 0
while count < 3:
    print(count)
    count = count + 1
```

### Functions
```python
fn greet(name):
    print("Hello, " + name)

greet("Romar")
```

### Comments
`#` begins a comment that continues to the end of the line.

## 3. Initial value types

| Type | Example |
|---|---|
| Number | `42`, `3.14` |
| String | `"hello"` |
| Boolean | `true`, `false` |
| Null | `null` |

Numbers are initially represented as 64-bit floating-point values in the interpreter.
The runtime may later distinguish integers and floating-point numbers if needed.

## 4. Initial operators

- Arithmetic: `+`, `-`, `*`, `/`
- Comparison: `==`, `!=`, `<`, `<=`, `>`, `>=`
- Unary: `-`, `!`
- Assignment: `=`

Operator precedence, highest to lowest:
1. Parentheses
2. Unary `!` and `-`
3. `*` and `/`
4. `+` and `-`
5. Comparisons
6. Equality

## 5. Initial grammar (simplified EBNF)

```text
program       → statement*
statement     → variable_decl | print_stmt | if_stmt
              | while_stmt | function_decl | expression_stmt
variable_decl → "let" IDENTIFIER "=" expression NEWLINE
print_stmt    → "print" "(" expression ")" NEWLINE
if_stmt       → "if" expression ":" NEWLINE INDENT statement*
                ("else" ":" NEWLINE INDENT statement*)?
while_stmt    → "while" expression ":" NEWLINE INDENT statement*
function_decl → "fn" IDENTIFIER "(" parameters? ")"
                ":" NEWLINE INDENT statement*
expression    → equality
equality      → comparison (("==" | "!=") comparison)*
comparison    → term ((">" | ">=" | "<" | "<=") term)*
term          → factor (("+" | "-") factor)*
factor        → unary (("*" | "/") unary)*
unary         → ("!" | "-") unary | primary
primary       → NUMBER | STRING | BOOLEAN | "null"
              | IDENTIFIER | "(" expression ")"
```

This grammar is deliberately incomplete and will be expanded alongside parser implementation.

## 6. Lexical rules

- Identifiers begin with an ASCII letter or underscore and may contain digits afterward.
- Keywords: `let`, `fn`, `if`, `else`, `while`, `true`, `false`, `null`, `print`.
- Both single-quoted and double-quoted strings are accepted.
- Initial string escapes: `\\n`, `\\t`, `\\r`, `\\\\`, `\\"`, `\\'`.
- Four spaces are recommended for indentation. Tabs in indentation are rejected.
- Blank lines and comment-only lines do not alter indentation.
- Newlines inside parentheses are ignored by the lexer.
- Indentation is represented internally by `INDENT` and `DEDENT` tokens.

## 7. Deliberate non-goals for v0.1

No classes, imports, modules, file I/O, networking, concurrency, native compilation, or foreign-function interface yet.

## 8. Roadmap

1. [x] Lexer and token tests (`src/token.rs`, `src/lexer.rs`).
2. [x] Parser and AST (`src/ast.rs`, `src/parser.rs`).
3. [x] Runtime values and environments (`src/value.rs`, `src/environment.rs`).
4. [x] Expression and statement evaluation (`src/interpreter.rs`).
5. [x] Conditions, loops, functions, and lexical scope (`src/interpreter.rs`).
6. [x] REPL, CLI, diagnostics, and documentation (`src/repl.rs`, `src/diagnostic.rs`, `src/main.rs`).
7. [x] Compatibility and robustness testing (`tests/robustness_integration.rs`).
8. [x] v0.2.0 expansion: `return`, `elif`, `and`/`or`, `%`, `for..in`, `break`/`continue`, mutable lists & indexing, and built-ins (`len`, `str`, `num`, `type_of`, `range`, `push`, `pop`, `input`).
9. [x] v0.3.0 expansion: Likha identity, insertion-ordered dictionaries (`{}`), inline lambdas (`fn(x): expr`), `in` membership operator, compound assignments (`+=`, `-=`, `*=`, `/=`, `%=`), `try`/`catch` error handling, standard built-ins (`keys`, `values`, `remove`, `split`, `join`, `abs`, `min`, `max`), and semantic analysis (`src/sema.rs`, `likha check`).
10. [ ] v0.4.0+ compiler pipeline: IR, `.lbc` bytecode compiler & disassembler, Likha VM, and cross-platform LLVM native compilation (see [ARCHITECTURE.md](ARCHITECTURE.md)).
