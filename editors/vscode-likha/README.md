# Likha Language Extension for VS Code

Syntax highlighting, live **Language Server Protocol (LSP)** diagnostics, context-aware autocomplete, hover documentation, go-to-definition (including cross-file imports), function signature help, and backend snippets (`lhttp`, `ldb`, `lroute`, `lclass`, `ljwt`) for `.src` files.

## Prerequisites
Install the `likha` CLI (`v1.4.0+`) so `likha lsp` is on your `PATH` (or configure `"likha.executablePath"` in VS Code Settings).

## Quick Local Install (Windows — zero `npm install` needed!)

**Command Prompt (CMD):**
```bat
xcopy /E /I /Y editors\vscode-likha "%USERPROFILE%\.vscode\extensions\likha-lang"
```

**PowerShell:**
```powershell
Copy-Item -Path editors\vscode-likha -Destination "$env:USERPROFILE\.vscode\extensions\likha-lang" -Recurse -Force
```

Then reload VS Code (`Ctrl+Shift+P` → **Developer: Reload Window**).

## Quick Local Install (macOS / Linux)

```sh
mkdir -p ~/.vscode/extensions/likha-lang
cp -r editors/vscode-likha/* ~/.vscode/extensions/likha-lang/
```
