#!/usr/bin/env bash
# Builds FFmpeg from source (static libs) for the Rust Player playback engine.
# Intended to run inside GitHub Actions runners (macOS/Linux), not locally.
# Prints the install prefix so the caller can point FFMPEG_DIR at it.
#
# Scratch paths live under BUILD_ROOT, which CI sets to $RUNNER_TEMP.
set -euo pipefail

# Keep stdout for the final prefix line only; build output goes to stderr so
# callers that capture stdout (e.g. CI writing it to $GITHUB_ENV) get just the path.
exec 3>&1
exec 1>&2

FFMPEG_COMMIT="74e4393595cf2b5857f0da925c4e0dd74ea306e5"
jobs="${MPV_BUILD_JOBS:-4}"
if [[ ! "$FFMPEG_COMMIT" =~ ^[0-9a-f]{40}$ ]]; then
  echo "FFMPEG_COMMIT must be a full 40-character commit SHA." >&2
  exit 1
fi

build_root="${BUILD_ROOT:-$PWD/.ffmpeg-build}"
prefix="$build_root/ffmpeg-install"
src="$build_root/ffmpeg-src"

mkdir -p "$prefix" "$build_root"

if [[ ! -f "$prefix/lib/libavcodec.a" ]]; then
  if [[ ! -d "$src/.git" ]]; then
    mkdir -p "$src"
    git -C "$src" init -q
    git -C "$src" remote add origin https://github.com/FFmpeg/FFmpeg.git
    git -C "$src" fetch --depth 1 origin "$FFMPEG_COMMIT"
    git -C "$src" checkout -q FETCH_HEAD
  fi

  (
    cd "$src"
    actual_commit="$(git rev-parse HEAD)"
    if [[ "$actual_commit" != "$FFMPEG_COMMIT" ]]; then
      echo "FFmpeg checkout mismatch: expected $FFMPEG_COMMIT, got $actual_commit" >&2
      exit 1
    fi
    ./configure \
      --prefix="$prefix" \
      --enable-static \
      --disable-shared \
      --disable-programs \
      --disable-doc \
      --disable-avdevice \
      --disable-avfilter \
      --disable-autodetect \
      --enable-protocol=file,http,https,tcp,udp,rtp,rtsp,hls \
      --enable-demuxer=mpegts,hls,matroska,mp3,aac,flv \
      --enable-parser=h264,aac,hevc,mpeg4video,mpegaudio,opus,vorbis \
      --enable-decoder=h264,hevc,mpeg2video,mpeg4,aac,mp3,opus,vorbis,flac,ac3,eac3 \
      --enable-swscale \
      --enable-swresample \
      --enable-network \
      --enable-pthreads
    make -j"$jobs"
    make install
  )
fi

echo "$prefix" >&3
