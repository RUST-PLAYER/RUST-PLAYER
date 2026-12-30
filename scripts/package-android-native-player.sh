#!/usr/bin/env bash
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
work="${RUNNER_TEMP:-$(mktemp -d)}/rust-player-mpv-android"
work_prefix="$work/mpv-android/buildscripts/prefix"
prefix="${MPV_ANDROID_PREFIX_CACHE:-$work_prefix}"
mkdir -p "$work"
trap 'rm -rf "$work"' EXIT

mpv_prefix_ready() {
  [[ -d "$prefix" ]] || return 1
  local arch lib
  for arch in arm64 armv7l x86 x86_64; do
    for lib in mpv avcodec avformat avutil avfilter swresample swscale; do
      [[ -f "$prefix/$arch/lib/lib$lib.so" ]] || return 1
    done
  done
  [[ -f "$prefix/x86/.ffmpeg-x86asm" ]] || return 1
}

if mpv_prefix_ready; then
  echo "Using cached mpv/FFmpeg Android libraries from $prefix"
else
  rm -rf "$work/mpv-android"
  git init -q "$work/mpv-android"
  git -C "$work/mpv-android" fetch -q --depth 1 https://github.com/mpv-android/mpv-android.git 1a43d487d24f9512c4051f73a1475856c67ad9ac
  git -C "$work/mpv-android" checkout -q FETCH_HEAD
  # Upstream disables FFmpeg assembly for 32-bit x86; keep it enabled and
  # tell nasm to emit PIC so shared FFmpeg libraries link and 4K software
  # HEVC fallback remains usable on x86 devices/emulators.
  ffmpeg_script="$work/mpv-android/buildscripts/scripts/ffmpeg.sh"
  if [[ -f "$ffmpeg_script" ]]; then
    sed -i 's|cpu="i686 --disable-asm"|cpu="i686"; export NASMENV="-DPIC=1"|' "$ffmpeg_script"
  fi
  if ! command -v nasm >/dev/null 2>&1; then
    echo "nasm is required to build FFmpeg with x86 assembly optimizations" >&2
    exit 1
  fi
  cd "$work/mpv-android/buildscripts"
  if [[ -n "${ANDROID_HOME:-}" ]]; then
    mkdir -p sdk
    ln -s "$ANDROID_HOME" sdk/android-sdk-linux
  fi
  # download.sh fetches mpv/FFmpeg sources over HTTP and can fail transiently
  # (e.g. raw.githubusercontent.com returning 503, wget exit code 8), so retry it.
  download_ok=0
  for attempt in 1 2 3 4 5; do
    if ./download.sh; then
      download_ok=1
      break
    fi
    echo "download.sh attempt $attempt failed; retrying in 20s..." >&2
    sleep 20
  done
  if [[ "$download_ok" -ne 1 ]]; then
    echo "download.sh failed after 5 attempts" >&2
    exit 1
  fi

  # mbedTLS's Makefile builds static archives without -fPIC, which breaks
  # linking libmpv.so on Android (e.g. R_AARCH64_ADR_PREL_PG_HI21). Force PIC.
  mbedtls_script="$work/mpv-android/buildscripts/scripts/mbedtls.sh"
  if [[ -f "$mbedtls_script" ]] && ! grep -q 'export CFLAGS=.*-fPIC' "$mbedtls_script"; then
    sed -i 's|^opts=(|export CFLAGS="${CFLAGS:-} -fPIC"\nopts=(|' "$mbedtls_script"
  fi

  for arch in arm64 armv7l x86 x86_64; do
    ./buildall.sh --arch "$arch" mpv
  done
  mkdir -p "$work_prefix/x86"
  : > "$work_prefix/x86/.ffmpeg-x86asm"
  cd "$root"
  if [[ "$prefix" != "$work_prefix" ]]; then
    rm -rf "$prefix"
    mkdir -p "$prefix"
    cp -a "$work_prefix/." "$prefix/"
  fi
fi

bash "$root/scripts/setup-android-player.sh"
jni="$root/src-tauri/gen/android/app/src/main/jniLibs"
mkdir -p "$jni"

copy_runtime() {
  local source_arch="$1" abi="$2" source="$prefix/$1/lib/libmpv.so"
  [[ -f "$source" ]] || { echo "Missing libmpv for $source_arch" >&2; exit 1; }
  mkdir -p "$jni/$abi"
  # libmpv depends on the shared FFmpeg libraries built next to it.
  install -m 0755 "$(dirname "$source")"/*.so "$jni/$abi/"
  local ndk_abi
  case "$abi" in
    arm64-v8a) ndk_abi=aarch64-linux-android ;;
    armeabi-v7a) ndk_abi=arm-linux-androideabi ;;
    x86) ndk_abi=i686-linux-android ;;
    x86_64) ndk_abi=x86_64-linux-android ;;
    *) echo "Unsupported Android ABI: $abi" >&2; exit 1 ;;
  esac
  local cxx=""
  if [[ -d "$work/mpv-android/buildscripts/sdk" ]]; then
    cxx="$(find "$work/mpv-android/buildscripts/sdk" -path "*/sysroot/usr/lib/$ndk_abi/libc++_shared.so" -print -quit)"
  fi
  if [[ -z "$cxx" ]]; then
    local ndk_root="${ANDROID_NDK_ROOT:-${ANDROID_NDK_HOME:-${NDK_HOME:-}}}"
    [[ -n "$ndk_root" ]] || { echo "Android NDK path is not set" >&2; exit 1; }
    # mpv-android's pinned build scripts target NDK r30. Mixing an older
    # NDK's libc++_shared.so leaves unresolved C++ symbols in libmpv.so.
    local ndk_revision=""
    if [[ -f "$ndk_root/source.properties" ]]; then
      ndk_revision="$(sed -n 's/^Pkg\.Revision *= *//p' "$ndk_root/source.properties" | tr -d '\r' | head -n 1)"
    fi
    if [[ "$ndk_revision" != "30.0.16248370" ]]; then
      echo "Android NDK 30.0.16248370 is required for mpv-android's libc++ ABI (found '${ndk_revision:-unknown}' at $ndk_root)" >&2
      exit 1
    fi
    cxx="$(find "$ndk_root" -path "*/sysroot/usr/lib/$ndk_abi/libc++_shared.so" -print -quit)"
  fi
  [[ -n "$cxx" && -f "$cxx" ]] || { echo "Missing libc++_shared for $abi" >&2; exit 1; }
  install -m 0755 "$cxx" "$jni/$abi/libc++_shared.so"
}

copy_runtime arm64 arm64-v8a
copy_runtime armv7l armeabi-v7a
copy_runtime x86 x86
copy_runtime x86_64 x86_64

# cargo-ndk invokes `cargo metadata` in the current directory, ignoring
# --manifest-path, so run it from inside the native-player crate.
cd "$root/native-player"
if ! command -v cargo-ndk >/dev/null 2>&1; then
  cargo install cargo-ndk --locked
fi
cargo ndk -t arm64-v8a -t armeabi-v7a -t x86 -t x86_64 -o "$jni" build --release

for abi in arm64-v8a armeabi-v7a x86 x86_64; do
  [[ -f "$jni/$abi/librust_player_native.so" ]] || {
    echo "Missing Rust native player for $abi" >&2
    exit 1
  }
done

for abi in arm64-v8a armeabi-v7a x86 x86_64; do
  for lib in mpv avcodec avformat avutil avfilter swresample swscale; do
    [[ -f "$jni/$abi/lib$lib.so" ]] || { echo "Missing lib$lib.so for $abi" >&2; exit 1; }
  done
done

echo "Bundled mpv and Rust playback libraries for four Android ABIs"
