# Likha Language Extension for VS Code (`v2.0.0`)

Full IDE support for **Likha (`.src`)** — zero `npm` dependencies, powered directly by `likha lsp` and `likha dap`.

## Features

- **Syntax Highlighting** — keywords, classes, methods, property access, imports, triple-quoted multiline SQL/strings, and built-in modules (`database`, `http`, `crypto`).
- **Real-Time Diagnostics (LSP)** — live lexer, parser, and semantic errors as you type, including **"Did you mean `...`?"** typo hints.
- **Code Formatting (`Shift+Alt+F`)** — consistent 4-space indentation and canonical spacing via `textDocument/formatting` (same engine as `likha fmt`).
- **Context-Aware Autocomplete** — keywords, built-ins, local/global variables, functions, classes, and dot-completion for `database.`, `http.`, `crypto.`, `db.`, `app.`, instances, and imported modules.
- **Hover Docs, Go-to-Definition (`F12`), & Signature Help** — jump straight to declarations and imported modules.
- **Interactive Debugging (`F5`, DAP)** — set breakpoints in `.src` files, step over/in/out, inspect call stack, local & global variables, and evaluate watch expressions via `likha dap`.
- **Snippets** — `lfn`, `lfor`, `lfori`, `lwhile`, `ltry`, `limport`, `lmain`, `lclass`, `lhttp`, `ldb`, `lroute`, `ljwt`.

## Install via VSIX (Recommended)

From the Likha repository root:

```powershell
powershell -ExecutionPolicy Bypass -File scripts\package-vsix.ps1
code --install-extension dist\likha-lang-2.0.0.vsix
```

Or copy directly into VS Code's extensions folder:

```cmd
xcopy /E /I /Y editors\vscode-likha "%USERPROFILE%\.vscode\extensions\likha-lang"
```

Then reload VS Code (`Ctrl+Shift+P` -> `Developer: Reload Window`).

## Configuration

| Setting | Default | Description |
|---|---|---|
| `likha.executablePath` | `"likha"` | Path to the `likha` executable used for `likha lsp` and `likha dap`. |

## Automated Extension Tests

```cmd
node editors\vscode-likha\test\extension.test.js
```
