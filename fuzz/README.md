# Likha Fuzzing & Property-Based Testing (`fuzz/`)

This directory holds Likha's **libFuzzer / `cargo-fuzz`** fuzz targets alongside the cross-platform **`proptest`** suite in [`tests/v21_m5_proptest_fuzz_integration.rs`](../tests/v21_m5_proptest_fuzz_integration.rs).

## Available `cargo-fuzz` Targets

| Target | Pipeline Stage Covered | Safety Invariant |
|---|---|---|
| `fuzz_lexer` | `Lexer::scan_tokens` | Never panics on arbitrary UTF-8 input |
| `fuzz_parser` | `Lexer -> Parser::parse` | Never panics, hangs, or overflows stack |
| `fuzz_sema` | `Lexer -> Parser -> SemanticAnalyzer` | Never panics on any parsed AST |
| `fuzz_compiler` | `Frontend -> Compiler (debug & release) -> LBC round-trip` | Never panics; compiled `.lbc` always decodes & validates |
| `fuzz_bytecode_decode` | `BytecodeModule::decode -> validate` | Never panics on arbitrary or mutated `.lbc` bytes |
| `fuzz_runtime` | `Interpreter` & `Vm` (step-bounded, side-effects blocked) | Never panics or hangs in infinite loops |

## Running `proptest` (Windows, Linux, macOS — Stable Rust)

The `proptest` suite runs automatically as part of `cargo test`:

```bash
cargo test --test v21_m5_proptest_fuzz_integration
```

To run a deeper randomized campaign (for example, 2,000 cases per property):

```bash
PROPTEST_CASES=2000 cargo test --test v21_m5_proptest_fuzz_integration --release
```

## Running `cargo-fuzz` (Linux / macOS / WSL — Nightly Rust)

`libfuzzer-sys` requires Rust nightly and a Unix-like host (Linux, macOS, or Windows Subsystem for Linux):

```bash
cargo install cargo-fuzz
cargo +nightly fuzz run fuzz_lexer -- -max_total_time=60
cargo +nightly fuzz run fuzz_parser -- -max_total_time=60
cargo +nightly fuzz run fuzz_sema -- -max_total_time=60
cargo +nightly fuzz run fuzz_compiler -- -max_total_time=60
cargo +nightly fuzz run fuzz_bytecode_decode -- -max_total_time=60
cargo +nightly fuzz run fuzz_runtime -- -max_total_time=60
```

Any crash input discovered by `cargo-fuzz` is saved under `fuzz/artifacts/<target>/` and should be turned into a permanent regression test under `tests/`.
