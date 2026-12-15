# Getting Started with Likha (`v2.0.0`)

Build and ship your first Likha program — from installation to a standalone native executable — in under 5 minutes.

---

## 1. Install Likha

### Windows (PowerShell)
```powershell
powershell -ExecutionPolicy Bypass -File scripts\install.ps1
```

### Linux / macOS
```bash
bash scripts/install.sh
```

### From Source (Rust / Cargo)
```bash
git clone https://github.com/DiAmOndR0ns/LIKHA.git
cd LIKHA
cargo install --path .
likha --version
```

This installs both `likha` (CLI, interpreter, VM, compiler, package manager, formatter, DAP) and `likha-lsp` (standalone Language Server).

---

## 2. Install VS Code Support (Optional, Recommended)

```powershell
powershell -ExecutionPolicy Bypass -File scripts\package-vsix.ps1
code --install-extension dist\likha-lang-2.0.0.vsix
```
Reload VS Code to get real-time diagnostics, autocomplete, hover docs, `F12` go-to-definition, `Shift+Alt+F` formatting, and `F5` interactive breakpoint debugging.

---

## 3. Write & Run Your First Script

Create `hello.src`:
```python
import datetime

fn greet(name):
    return "Mabuhay, " + name + "! (" + datetime.now_iso() + ")"

print(greet("Likha"))
```

Run it on the Interpreter, check it statically, format it, or run it on the ~9x faster Bytecode VM:
```bash
likha check hello.src
likha fmt hello.src
likha run hello.src
likha run --vm --release hello.src
```

---

## 4. Compile to a Standalone Native Executable

```bash
likha build hello.src --emit exe --release -o hello.exe
./hello.exe
```
The resulting executable runs with zero external runtime or `.src` files required.

---

## 5. Write & Run Tests

Create `math_test.src`:
```python
import testing

fn square(x):
    return x * x

testing.assert_eq(square(6), 36)
testing.assert_ne(square(3), 10)
```

Run with the built-in test runner:
```bash
likha test math_test.src
likha test --vm math_test.src
```

---

## 6. Scaffold a Full Backend API Project

```bash
likha init my-api
cd my-api
likha check
likha run --vm --release
```
Open `http://127.0.0.1:8080` in your browser! See [BACKEND_TUTORIAL.md](BACKEND_TUTORIAL.md) for a complete walkthrough.
