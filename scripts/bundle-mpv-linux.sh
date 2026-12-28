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
# Ship the shared libraries mpv links against. glibc, GL and display-server
# libraries must come from the user's system.
libs="$(dirname "$destination")/lib"
rm -rf "$libs" && mkdir -p "$libs"
ldd "$destination" | awk '$3 ~ /^\// {print $3}' |
  grep -Ev '/(ld-linux|lib(c|m|dl|rt|pthread|resolv|stdc\+\+|gcc_s|GL|GLX|GLdispatch|EGL|OpenGL|drm|gbm|X11|xcb|wayland-[a-z]+|asound)\.so)' |
  while read -r lib; do cp -L "$lib" "$libs/"; done
LD_LIBRARY_PATH="$libs" "$destination" --version >/dev/null
echo 'Bundled and verified Linux mpv runtime'
