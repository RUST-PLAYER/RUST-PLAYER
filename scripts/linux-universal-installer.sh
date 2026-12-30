#!/usr/bin/env bash
# Universal Linux launcher: detects the host architecture and runs the matching
# embedded AppImage. The release workflow appends both AppImages as a gzip tar
# archive after this header and fills in the payload line number below.
set -euo pipefail

ARCH="$(uname -m)"
case "$ARCH" in
  x86_64|amd64) ABI="x86_64" ;;
  aarch64|arm64) ABI="aarch64" ;;
  *)
    echo "Rust Player: unsupported Linux architecture '$ARCH' (supported: x86_64, aarch64)." >&2
    exit 1
    ;;
esac

SELF="$0"
if [[ ! -f "$SELF" ]]; then
  SELF="$(command -v -- "$SELF")"
fi

PAYLOAD_LINE=__PAYLOAD_LINE__
TMP_DIR="$(mktemp -d "${TMPDIR:-/tmp}/rust-player.XXXXXX")"
cleanup() { rm -rf "$TMP_DIR"; }
trap cleanup EXIT

APP="$TMP_DIR/rust-player-linux-$ABI.AppImage"
tail -n +"$PAYLOAD_LINE" "$SELF" | tar -xzf - -C "$TMP_DIR" "rust-player-linux-$ABI.AppImage"
chmod +x "$APP"

if [[ ! -e /dev/fuse ]] || ! command -v fusermount >/dev/null 2>&1; then
  export APPIMAGE_EXTRACT_AND_RUN=1
fi

"$APP" "$@"
exit 0
