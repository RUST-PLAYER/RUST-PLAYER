#!/usr/bin/env bash
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

git clone --depth 1 https://github.com/mpv-player/mpv-build.git "$work/mpv-build"
cd "$work/mpv-build"
./rebuild -j"${MPV_BUILD_JOBS:-2}"

player="$work/mpv-build/mpv/build/mpv"
destination="$root/src-tauri/resources/mpv/mpv"
[[ -x "$player" ]] || { echo 'mpv-build did not produce a runnable player' >&2; exit 1; }
mkdir -p "$(dirname "$destination")"
install -m 0755 "$player" "$destination"
"$destination" --version >/dev/null
echo 'Bundled and verified Linux mpv runtime'
