#!/usr/bin/env sh
# Likha Programming Language — Linux & macOS SDK Installer
# Usage:
#   curl -fsSL https://raw.githubusercontent.com/DiAmOndR0ns/LIKHA/main/scripts/install.sh | sh
#
# Optional environment overrides:
#   LIKHA_VERSION="v2.0.0"
#   LIKHA_HOME="$HOME/.likha"
#   LIKHA_REPO="DiAmOndR0ns/LIKHA"

set -eu

REPO="${LIKHA_REPO:-DiAmOndR0ns/LIKHA}"
VERSION="${LIKHA_VERSION:-latest}"
LIKHA_HOME="${LIKHA_HOME:-$HOME/.likha}"
BIN_DIR="$LIKHA_HOME/bin"

OS="$(uname -s)"
ARCH="$(uname -m)"

case "$OS" in
  Linux)
    case "$ARCH" in
      x86_64|amd64) ASSET="likha-x86_64-linux-gnu.tar.gz" ;;
      *) echo "Unsupported Linux architecture: $ARCH" >&2; exit 1 ;;
    esac
    ;;
  Darwin)
    case "$ARCH" in
      arm64|aarch64) ASSET="likha-aarch64-macos.tar.gz" ;;
      x86_64)        ASSET="likha-x86_64-macos.tar.gz" ;;
      *) echo "Unsupported macOS architecture: $ARCH" >&2; exit 1 ;;
    esac
    ;;
  *)
    echo "Unsupported OS: $OS (use scripts/install.ps1 on Windows)" >&2
    exit 1
    ;;
esac

if [ "$VERSION" = "latest" ]; then
  URL="https://github.com/$REPO/releases/latest/download/$ASSET"
else
  case "$VERSION" in
    v*) ;;
    *) VERSION="v$VERSION" ;;
  esac
  URL="https://github.com/$REPO/releases/download/$VERSION/$ASSET"
fi

echo "Installing Likha SDK ($ASSET)..."
mkdir -p "$BIN_DIR"

TMP_DIR="$(mktemp -d)"
trap 'rm -rf "$TMP_DIR"' EXIT

echo "Downloading $URL ..."
curl -fsSL "$URL" -o "$TMP_DIR/$ASSET"

echo "Extracting to $LIKHA_HOME ..."
tar -xzf "$TMP_DIR/$ASSET" -C "$TMP_DIR"

if [ ! -f "$TMP_DIR/likha" ]; then
  echo "Error: downloaded archive did not contain 'likha' binary." >&2
  exit 1
fi

mv "$TMP_DIR/likha" "$BIN_DIR/likha"
chmod +x "$BIN_DIR/likha"

if [ -f "$TMP_DIR/likha-lsp" ]; then
  mv "$TMP_DIR/likha-lsp" "$BIN_DIR/likha-lsp"
  chmod +x "$BIN_DIR/likha-lsp"
fi

for doc in README.md LANGUAGE_SPEC.md ARCHITECTURE.md CHANGELOG.md; do
  if [ -f "$TMP_DIR/$doc" ]; then
    mv "$TMP_DIR/$doc" "$LIKHA_HOME/$doc"
  fi
done

INSTALLED_VER="$("$BIN_DIR/likha" --version)"
echo ""
echo "Successfully installed $INSTALLED_VER to $BIN_DIR/likha"

case ":${PATH}:" in
  *":$BIN_DIR:"*) ;;
  *)
    echo ""
    echo "Add Likha to your PATH by adding this line to ~/.bashrc or ~/.zshrc:"
    echo "  export PATH=\"\$HOME/.likha/bin:\$PATH\""
    ;;
esac

echo "Get started: likha init my-api"
