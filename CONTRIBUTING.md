# Contributing to Likha

Thank you for helping grow **Likha** (*Write once. Build anywhere.*)!

## 1. Local Development Setup

Requirements:
- Rust stable toolchain & Cargo (`rustup` recommended)
- Node.js (optional, for running the VS Code extension test suite)

```bash
git clone https://github.com/DiAmOndR0ns/LIKHA.git
cd LIKHA
cargo check --tests
cargo test
node editors/vscode-likha/test/extension.test.js
```

## 2. Core Engineering Principles

1. **Interpreter & VM Parity:** Any language feature, operator, built-in, or native module MUST behave identically on the Tree-Walk Interpreter (`src/interpreter.rs`), Stack Bytecode VM (`src/vm.rs`), and Standalone Native Executable (`--emit exe`).
2. **Minimal Dependencies:** Avoid adding external Rust crates or `npm` dependencies unless there is a compelling technical reason (only bundled `rusqlite` is used today).
3. **Zero Warnings:** `cargo check --tests` and `cargo test` must pass with 0 compiler warnings.
4. **Tests for Every Change:** Add unit tests alongside new modules and integration tests under `tests/` covering both success and error paths.
5. **Update LSP & Docs:** When adding a built-in or native module, update `src/sema.rs`, `src/lsp/docs.rs`, `src/lsp/analysis.rs`, `editors/vscode-likha/syntaxes/likha.tmLanguage.json`, and `docs/STDLIB.md`.

## 3. Pull Request Checklist

- [ ] `cargo check --tests` passes with 0 warnings
- [ ] `cargo test` passes 100%
- [ ] `node editors/vscode-likha/test/extension.test.js` passes
- [ ] `likha fmt --check` passes on any new/modified `.src` examples
- [ ] `likha bench` shows no unintended VM performance regressions
- [ ] Documentation updated (`LANGUAGE_SPEC.md`, `docs/`, `CHANGELOG.md`)
