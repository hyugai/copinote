#!/usr/bin/env bash
set -euo pipefail

REPO_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
MANIFEST_PATH="$REPO_DIR/Cargo.toml"
BUILT_BIN="$REPO_DIR/target/release/copinote"
INSTALL_DIR="${COPINOTE_INSTALL_DIR:-$HOME/.local/bin}"
INSTALL_PATH="$INSTALL_DIR/copinote"

if [[ ! -f "$MANIFEST_PATH" ]]; then
    echo "Error: Cargo.toml not found at $REPO_DIR" >&2
    exit 1
fi

# 1. Update repository (ff-only when working tree is clean).
if [[ -d "$REPO_DIR/.git" ]]; then
    if [[ -z "$(git -C "$REPO_DIR" status --porcelain)" ]]; then
        echo "Updating repository..."
        git -C "$REPO_DIR" pull --ff-only
    else
        echo "Skipping git pull (uncommitted changes detected in $REPO_DIR)."
    fi
fi

# 2. Build release binary.
echo "Building release binary..."
cargo build --release --manifest-path "$MANIFEST_PATH"

if [[ ! -f "$BUILT_BIN" ]]; then
    echo "Error: built binary not found at $BUILT_BIN" >&2
    exit 1
fi

# 3. Install atomically (safe even if copinote is currently running).
echo "Installing to $INSTALL_PATH..."
mkdir -p "$INSTALL_DIR"
TMP_BIN="$INSTALL_DIR/.copinote-install-$$.tmp"
trap 'rm -f "$TMP_BIN"' EXIT
cp "$BUILT_BIN" "$TMP_BIN"
chmod 755 "$TMP_BIN"
mv "$TMP_BIN" "$INSTALL_PATH"
trap - EXIT

# 4. Clean build artifacts to keep repository disk usage small.
echo "Cleaning build artifacts..."
cargo clean --manifest-path "$MANIFEST_PATH"

echo "Installed copinote at $INSTALL_PATH."

case ":$PATH:" in
    *":$INSTALL_DIR:"*) ;;
    *)
        echo "Note: $INSTALL_DIR is not in your PATH. Add:"
        echo "  export PATH=\"$INSTALL_DIR:\$PATH\""
        ;;
esac
