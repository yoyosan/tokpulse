#!/usr/bin/env bash
set -euo pipefail

REPO="yoyosan/tokpulse"
INSTALL_DIR="${TOKPULSE_INSTALL_DIR:-$HOME/.local/bin}"
VERSION="${TOKPULSE_VERSION:-latest}"

OS=$(uname -s)
ARCH=$(uname -m)

case "$OS" in
  Darwin)
    case "$ARCH" in
      arm64|aarch64) TARGET="aarch64-apple-darwin" ;;
      x86_64)        TARGET="x86_64-apple-darwin" ;;
      *) echo "Unsupported macOS architecture: $ARCH" >&2; exit 1 ;;
    esac
    ;;
  Linux)
    case "$ARCH" in
      x86_64) TARGET="x86_64-unknown-linux-gnu" ;;
      *) echo "Unsupported Linux architecture: $ARCH (build from source with cargo)" >&2; exit 1 ;;
    esac
    ;;
  *)
    echo "Unsupported OS: $OS (download Windows .zip from https://github.com/$REPO/releases)" >&2
    exit 1
    ;;
esac

if [ "$VERSION" = "latest" ]; then
  TAG=$(curl -fsSL "https://api.github.com/repos/$REPO/releases/latest" \
    | grep -oE '"tag_name":\s*"[^"]+"' | head -1 | cut -d'"' -f4)
  if [ -z "$TAG" ]; then
    echo "Could not determine latest release tag." >&2
    exit 1
  fi
else
  TAG="$VERSION"
fi

ARCHIVE="tokpulse-${TAG}-${TARGET}.tar.gz"
BASE_URL="https://github.com/$REPO/releases/download/$TAG"
TMP_DIR=$(mktemp -d)
trap 'rm -rf "$TMP_DIR"' EXIT

echo "Downloading TokPulse ${TAG} (${TARGET})..."
curl -fsSL "$BASE_URL/$ARCHIVE" -o "$TMP_DIR/$ARCHIVE"
curl -fsSL "$BASE_URL/SHA256SUMS.txt" -o "$TMP_DIR/SHA256SUMS.txt"

echo "Verifying SHA-256 checksum..."
EXPECTED=$(grep " ${ARCHIVE}$" "$TMP_DIR/SHA256SUMS.txt" | awk '{print $1}')
if [ -z "$EXPECTED" ]; then
  echo "Checksum entry for $ARCHIVE not found in SHA256SUMS.txt" >&2
  exit 1
fi
if command -v sha256sum >/dev/null 2>&1; then
  ACTUAL=$(sha256sum "$TMP_DIR/$ARCHIVE" | awk '{print $1}')
else
  ACTUAL=$(shasum -a 256 "$TMP_DIR/$ARCHIVE" | awk '{print $1}')
fi
if [ "$EXPECTED" != "$ACTUAL" ]; then
  echo "Checksum mismatch! Expected $EXPECTED, got $ACTUAL" >&2
  exit 1
fi

tar -xzf "$TMP_DIR/$ARCHIVE" -C "$TMP_DIR"
mkdir -p "$INSTALL_DIR"
rm -f "$INSTALL_DIR/tokpulse"
install -m 755 "$TMP_DIR/tokpulse" "$INSTALL_DIR/tokpulse"

echo "Installed tokpulse ${TAG} to ${INSTALL_DIR}/tokpulse"
if ! echo ":$PATH:" | grep -q ":${INSTALL_DIR}:"; then
  echo "Add to your PATH: export PATH=\"${INSTALL_DIR}:\$PATH\""
fi
echo "Next steps:"
echo "  tokpulse autostart install  # start menu bar / tray app now & at login"
echo "  tokpulse doctor             # detect local coding agents"
echo "  tokpulse report --open      # open offline ECharts 6 dashboards"
echo "  tokpulse tray               # or run tray app in the foreground"
