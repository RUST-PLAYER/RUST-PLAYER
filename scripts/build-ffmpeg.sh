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

FFMPEG_TAG="n6.1.1"
jobs="${MPV_BUILD_JOBS:-4}"

build_root="${BUILD_ROOT:-$PWD/.ffmpeg-build}"
prefix="$build_root/ffmpeg-install"
src="$build_root/ffmpeg-src"

mkdir -p "$prefix" "$build_root"

if [[ ! -f "$prefix/lib/libavcodec.a" ]]; then
  if [[ ! -d "$src/.git" ]]; then
    git clone --depth 1 --branch "$FFMPEG_TAG" \
      https://github.com/FFmpeg/FFmpeg.git "$src"
  fi

  (
    cd "$src"
    ./configure \
      --prefix="$prefix" \
      --enable-static \
      --disable-shared \
      --disable-programs \
      --disable-doc \
      --disable-avdevice \
      --disable-avfilter \
      --disable-postproc \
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
