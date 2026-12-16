# Likha v2.1 Installation & Developer Experience Validation Report

This guide serves both as the **first-time developer onboarding verification checklist** and the **clean-environment installation report** for **Likha v2.1.0**.

---

## 1. Clean Installation Methods

### Windows (PowerShell — Recommended SDK Installer)
```powershell
irm https://raw.githubusercontent.com/DiAmOndR0ns/LIKHA/main/scripts/install.ps1 | iex
```
Installs `likha.exe` and `likha-lsp.exe` to `%USERPROFILE%\.likha\bin` and adds it to User `PATH`.

### Linux & macOS (Shell SDK Installer)
```sh
curl -fsSL https://raw.githubusercontent.com/DiAmOndR0ns/LIKHA/main/scripts/install.sh | sh
```
Installs `likha` and `likha-lsp` to `$HOME/.likha/bin`.

### From Source (Rust >= 1.88)
```bash
cargo install --path .
```

### VS Code Extension (`.vsix`)
Download `likha-lang-2.1.0.vsix` from the GitHub Release (or build locally on Windows with `powershell -ExecutionPolicy Bypass -File scripts\package-vsix.ps1`) and install:
```bash
code --install-extension likha-lang-2.1.0.vsix
```

---

## 2. Clean-Environment End-to-End Verification Checklist

Every step below is verified both manually in a clean workspace and automatically via `tests/v21_m8_m9_dx_and_install_integration.rs`:

1. **CLI Identity & Help**
   - `likha --version` -> prints `Likha v2.1.0`
   - `likha --help` -> prints all CLI subcommands (`init`, `add`, `remove`, `install`, `update`, `publish`, `run`, `check`, `test`, `bench`, `fmt`, `build`, `disasm`, `lsp`, `dap`, `target list`, `clean`)
2. **Project Initialization & Validation**
   - `likha init hello_world` scaffolds `likha.toml`, `src/main.src`, and tests
   - `likha check` validates syntax & semantics cleanly
   - `likha fmt --check` confirms canonical 4-space formatting and idempotence
3. **Execution & Compilation**
   - `likha run script.src -- arg1 arg2` (Interpreter)
   - `likha run --vm --release script.src -- arg1 arg2` (Bytecode VM)
   - `likha build script.src --release -o script.lbc` & `likha run script.lbc`
   - `likha build script.src --emit exe --release -o script.exe` & run standalone binary with zero runtime dependencies
4. **Package Management**
   - `likha add <pkg> --path <dir>` adds dependency to `likha.toml`, locks SHA-256 in `likha.lock`, and installs into `.likha/packages/`
   - `likha remove <pkg>` cleanly removes dependency and prunes `.likha/packages/`
5. **VS Code Extension & IDE Tooling**
   - Automated test suite (`node editors/vscode-likha/test/extension.test.js`) validates `package.json`, `language-configuration.json`, TextMate grammar regex compilation, snippets, LSP diagnostics/formatting, and DAP `initialize` handshake.
   - Open any `.src` file in VS Code to confirm syntax highlighting, real-time LSP diagnostics, autocomplete, hover docs, `F12` go-to-definition, `Shift+Alt+F` formatting, and `F5` breakpoints.

---

## 3. Known Installation Issues & Workarounds

| Platform | Issue | Cause & Workaround |
|---|---|---|
| Windows | `Access is denied (os error 5)` when running `cargo install --path .` | VS Code's active Likha extension holds `likha.exe lsp` open. Run `taskkill /F /IM likha.exe 2>nul` before reinstalling, then run **Developer: Reload Window** in VS Code. |
| Windows | `scripts\package-vsix.ps1` blocked by PowerShell execution policy | Run with `powershell -ExecutionPolicy Bypass -File scripts\package-vsix.ps1`. |
| Windows | Newly installed `likha` not found in already-open Command Prompt | Restart your terminal window so the updated User `PATH` (`%USERPROFILE%\.likha\bin`) takes effect. |
| Linux / macOS | `likha` not found after `install.sh` | Add `export PATH="$HOME/.likha/bin:$PATH"` to `~/.bashrc` or `~/.zshrc` and reload your shell. |
| macOS Gatekeeper | Unsigned binary warning on downloaded release archive | Run `xattr -d com.apple.quarantine ~/.likha/bin/likha ~/.likha/bin/likha-lsp` or install from source via `cargo install --path .`. |
