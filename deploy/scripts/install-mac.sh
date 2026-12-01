#!/usr/bin/env bash
set -euo pipefail

# Quick installer for WinBridge CLI & MCP server on macOS / Linux
# Builds `winbridge` in release mode, installs to ~/.local/bin/winbridge,
# and initializes ~/.config/winbridge/config.toml if missing.

REPO_ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
BIN_DIR="${WINBRIDGE_INSTALL_DIR:-$HOME/.local/bin}"
CFG_DIR="${WINBRIDGE_CONFIG_DIR:-$HOME/.config/winbridge}"
CFG_FILE="$CFG_DIR/config.toml"

if ! command -v cargo >/dev/null 2>&1; then
  echo "Error: Rust toolchain (cargo) not found. Install it from https://rustup.rs" >&2
  exit 1
fi

echo "==> [1/3] Building winbridge-cli (release)..."
cd "$REPO_ROOT"
cargo build --release -p winbridge-cli

echo "==> [2/3] Installing binary to $BIN_DIR/winbridge..."
mkdir -p "$BIN_DIR"
rm -f "$BIN_DIR/winbridge"
cp "$REPO_ROOT/target/release/winbridge" "$BIN_DIR/winbridge"
chmod 755 "$BIN_DIR/winbridge"
if [[ "$(uname -s)" == "Darwin" ]] && command -v codesign >/dev/null 2>&1; then
  codesign --force --sign - "$BIN_DIR/winbridge" 2>/dev/null || true
fi

echo "==> [3/3] Initializing config directory ($CFG_DIR)..."
mkdir -p "$CFG_DIR/modules"
chmod 700 "$CFG_DIR"

if [[ ! -f "$CFG_FILE" ]]; then
  cp "$REPO_ROOT/deploy/config.toml.example" "$CFG_FILE"
  chmod 600 "$CFG_FILE"
  echo "Created starter config: $CFG_FILE (mode 0600)"
  echo "  -> Edit auth_token and endpoint(s) before running 'winbridge health'."
else
  echo "Existing config preserved: $CFG_FILE"
fi

echo ""
echo "WinBridge installed successfully!"
"$BIN_DIR/winbridge" --version

if [[ ":$PATH:" != *":$BIN_DIR:"* ]]; then
  echo ""
  echo "Note: $BIN_DIR is not in your PATH. Add this to ~/.zshrc or ~/.bashrc:"
  echo "  export PATH=\"$BIN_DIR:\$PATH\""
fi
