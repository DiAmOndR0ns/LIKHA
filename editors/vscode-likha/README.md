# Likha Language Extension for VS Code

Syntax highlighting, auto-indentation, `#` comments, triple-quoted multiline SQL highlighting, and backend snippets (`lhttp`, `ldb`, `lroute`, `lclass`, `ljwt`) for `.src` files.

## Quick Local Install (Windows)

From the Likha repository root:

```bat
xcopy /E /I /Y editors\vscode-likha "%USERPROFILE%\.vscode\extensions\likha-lang"
```

Then reload VS Code (`Ctrl+Shift+P` → **Developer: Reload Window**).

## Quick Local Install (macOS / Linux)

```sh
mkdir -p ~/.vscode/extensions/likha-lang
cp -r editors/vscode-likha/* ~/.vscode/extensions/likha-lang/
```
