#!/usr/bin/env bash
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
resources="$root/src-tauri/resources"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

case "$(uname -m)" in
  arm64) asset_arch=arm ;;
  x86_64) asset_arch=intel ;;
  *) echo "Unsupported macOS architecture: $(uname -m)" >&2; exit 1 ;;
esac

auth=()
if [[ -n "${GITHUB_TOKEN:-}" ]]; then auth=(-H "Authorization: Bearer $GITHUB_TOKEN"); fi
release="$(curl -fsSL --retry 5 --retry-all-errors -H 'User-Agent: rust-player-build' ${auth[@]+"${auth[@]}"} https://api.github.com/repos/mpv-player/mpv/releases/latest)"
tag="$(printf '%s' "$release" | jq -r '.tag_name')"
asset_name="mpv-${tag}-macos-15-${asset_arch}.zip"
asset="$(printf '%s' "$release" | jq -er --arg name "$asset_name" '.assets[] | select(.name == $name)')"
url="$(printf '%s' "$asset" | jq -r '.browser_download_url')"
digest="$(printf '%s' "$asset" | jq -r '.digest // empty')"
archive="$work/mpv.zip"
curl -fL --retry 5 --retry-all-errors "$url" -o "$archive"
if [[ "$digest" == sha256:* ]]; then
  expected="${digest#sha256:}"
  actual="$(shasum -a 256 "$archive" | awk '{print $1}')"
  [[ "$actual" == "$expected" ]] || { echo 'mpv archive SHA-256 mismatch' >&2; exit 1; }
fi

unzip -q "$archive" -d "$work/unpacked"
# The release zip wraps mpv.app in a tarball.
tar -xzf "$work/unpacked/mpv.tar.gz" -C "$work/unpacked"
app="$(find "$work/unpacked" -type d -name mpv.app -print -quit)"
[[ -n "$app" && -x "$app/Contents/MacOS/mpv" ]] || { echo 'mpv archive has no runnable mpv.app' >&2; exit 1; }
rm -rf "$resources/mpv.app"
cp -R "$app" "$resources/mpv.app"
"$resources/mpv.app/Contents/MacOS/mpv" --version >/dev/null
echo "Bundled and verified $asset_name"
