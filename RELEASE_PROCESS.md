# Likha Release Process

Follow this checklist whenever cutting a new release (e.g. `v2.0.0`).

## 1. Version Bump
Ensure the version matches across:
- `Cargo.toml` (`[package] version`)
- `editors/vscode-likha/package.json` (`version`)
- `LANGUAGE_SPEC.md`, `ARCHITECTURE.md`, `CHANGELOG.md`, and `README.md`

## 2. Full Verification Gate
Run every check cleanly with zero errors and zero warnings:

```bash
cargo check --tests
cargo test
node editors/vscode-likha/test/extension.test.js
likha bench examples/benchmark.src --runs 3
```

Verify CLI installation & VS Code VSIX packaging:
```powershell
cargo install --path .
likha --version
powershell -ExecutionPolicy Bypass -File scripts\package-vsix.ps1
```

## 3. Tag & Publish Release
GitHub Actions (`.github/workflows/ci.yml` and `.github/workflows/release.yml`) automatically verifies Windows, Linux, and macOS builds and attaches platform release archives when a `v*` tag is pushed:

```bash
git add -A
git commit -m "release(v2.0.0): Likha v2.0.0 stable ecosystem release"
git tag v2.0.0
git push origin main --tags
```

Attach `dist/likha-lang-2.0.0.vsix` to the GitHub Release alongside the Windows/Linux/macOS CLI binaries.
