#!/usr/bin/env bash
# Builds static 32-bit Windows FFmpeg libraries with MSVC for the playback
# engine. Run from an MSYS2 shell with the x86 MSVC environment loaded and
# make/nasm installed. Intended for GitHub Actions runners, not local use.
set -euo pipefail

src="$(cygpath -u "${1:?FFmpeg source directory required}")"
prefix="$(cygpath -u "${2:?FFmpeg install prefix required}")"

cd "$src"
./configure \
  --prefix="$prefix" \
  --toolchain=msvc \
  --arch=x86 \
  --enable-static \
  --disable-shared \
  --disable-programs \
  --disable-doc \
  --disable-debug \
  --disable-avdevice \
  --disable-avfilter \
  --disable-autodetect \
  --disable-everything \
  --enable-network \
  --enable-schannel \
  --enable-w32threads \
  --enable-protocol=file,http,https,tls,tcp,udp,rtp,rtsp,hls \
  --enable-demuxer=mpegts,hls,matroska,mp3,aac,flv \
  --enable-parser=h264,aac,hevc,mpeg4video,mpegaudio,opus,vorbis \
  --enable-decoder=h264,hevc,mpeg2video,mpeg4,aac,mp3,opus,vorbis,flac,ac3,eac3 \
  --enable-swscale \
  --enable-swresample

jobs="$(nproc 2>/dev/null || echo 4)"
make -j"$jobs"
make install

[[ -f "$prefix/lib/avcodec.lib" ]] || { echo "Missing 32-bit avcodec.lib" >&2; exit 1; }
[[ -f "$prefix/lib/avformat.lib" ]] || { echo "Missing 32-bit avformat.lib" >&2; exit 1; }
[[ -f "$prefix/include/libavcodec/avcodec.h" ]] || { echo "Missing FFmpeg headers" >&2; exit 1; }
