<p align="center">
  <img src="logo.svg" width="96" height="96" alt="Rust Player logo">
</p>

<h1 align="center">Rust Player</h1>

<p align="center">
  Open-source IPTV player for Xtream Codes, M3U/M3U8, and Stalker Portals — built with <strong>Pure Rust (`eframe` + `egui` + `glow` + `libmpv`)</strong> for Windows, macOS, Linux, Android, and Fire TV with <strong>Zero WebViews</strong>.
</p>

<p align="center">
  <img src="docs/pulse-player-home.png" alt="Rust Player home screen" width="760">
</p>

> **Disclaimer:** Rust Player is a media player only. It does not provide channels, movies, series, or subscriptions. Only use playlists you have the right to access.

---

## Architecture

Rust Player is a 100% native Rust application powered by `eframe` and `egui` with a `glow` OpenGL/GLES rendering backend. It completely eliminates WebViews across all platforms.

- **Embedded Video Engine:** High-performance hardware-accelerated video decoding and FBO rendering via dynamically loaded `libmpv` (`mpv_render_context` API). Decoded frames are rendered directly into OpenGL textures and composited inside the native UI rects.
- **Dynamic Loader (`libloading`):** Automatically locates and loads `libmpv-2.dll` / `libmpv.2.dylib` / `libmpv.so` at runtime from application resource folders or system paths. No build-time C library linking required.
- **Cross-Platform GL Loader (`gl_loader`):** Custom dynamic OpenGL/GLES proc address resolution across Windows (`wglGetProcAddress`), macOS (`OpenGL.framework`), Linux (`glXGetProcAddressARB`), and Android/Fire TV (`eglGetProcAddress`).
- **Multi-View Grid:** Run 2 or 4 simultaneous live streams in an in-app grid with independent audio muting and hardware-accelerated FBO targets per slot.
- **Low-Stutter IPTV Tuning:** Built-in copy-back hardware decoding (`hwdec=auto-copy` / `mediacodec-copy`), aggressive stream caching (`cache=yes`, `demuxer-max-bytes=64M`), and vsync synchronization.

---

## Download

Pre-built binaries and `SHA256SUMS.txt` checksums are attached to each release on the [Releases page](https://github.com/djs122/PULSE-PLAYER/releases).

| Platform | Download | Notes |
| --- | --- | --- |
| **Firestick / Fire TV** | Downloader code: **`6711683`** | Sideload APK with embedded OpenGL / libmpv support. |
| **Android & Android TV** | `.apk` (`aarch64`, `armv7`, `x86_64`) | Sideload on phones, tablets, or Android TV. |
| **Windows** | `.zip` / installer | x64 native Windows binary with bundled `libmpv-2.dll`. |
| **macOS** | `.tar.gz` / `.dmg` | Native Apple Silicon / Intel binary. |
| **Linux** | `.tar.gz` / AppImage | Native Linux binary with OpenGL / X11 / Wayland support. |

---

## Getting Started

1. Open Rust Player and select **Add playlist**.
2. Choose **Xtream Codes**, **M3U / M3U8 (URL or local file)**, or **Stalker Portal (MAC)**.
3. Enter your provider details and select **Save and connect**.
4. Browse **Live TV**, **Movies**, or **Series** from the Home screen.

---

## Feature Matrix

| Feature | Rust Player | TiviMate | VLC | Kodi |
| --- | :---: | :---: | :---: | :---: |
| License | MIT (open-source) | Proprietary | GPL (open-source) | GPL (open-source) |
| Price / ads | Free, no ads | Free tier + paid Pro | Free, no ads | Free, no ads |
| Runtime | Pure Rust (`eframe` + `egui` + `glow`) | Native Android | Native C | Native C++ |
| WebViews | **Zero (100% Native)** | No | No | No |
| Desktop (Win / macOS / Linux) | Yes | No | Yes | Yes |
| Android / Android TV / Fire TV | Yes | Yes | Yes | Yes |
| Xtream Codes / M3U / Stalker | Yes | Yes | M3U only | Via add-on |
| Multi-view (2 or 4 streams) | Included (Embedded GL) | Paid Pro | No | No |
| EPG (Xtream + XMLTV) | Yes | Yes | No | Via add-on |
| Auto-reconnect & format switch | Yes (`HLS ↔ TS`, `FLV → HLS`) | Partial | No | Add-on dependent |
| Startup playlist health checks | Yes | No | No | No |
| Full-screen + remote D-pad nav | Yes | Yes | Basic | Yes |
| Parental PIN & hidden categories | Yes | Yes | No | Yes |

---

## Building from Source

To build `rust-player-native` from source:

```bash
cd native-player
cargo build --release
```

Ensure a compatible `libmpv` shared library (`libmpv-2.dll` on Windows, `libmpv.2.dylib` on macOS, `libmpv.so` on Linux) is placed next to the executable or in a `resources/` folder.

---

## License

Released under the [MIT License](LICENSE). Uses `eframe`/`egui`, `glow`, `libloading`, and `libmpv`.
