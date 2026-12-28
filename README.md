<p align="center">
  <img src="logo.svg" width="96" height="96" alt="Rust Player logo">
</p>

<h1 align="center">Rust Player</h1>

<p align="center">
  Open-source IPTV player for Xtream Codes, M3U/M3U8, and Stalker Portals — the original HTML/CSS/JavaScript interface runs in Tauri, with Rust handling provider requests and native playback.
</p>

<p align="center">
  <img src="docs/pulse-player-home.png" alt="Rust Player home screen" width="760">
</p>

> **Disclaimer:** Rust Player is a media player only. It does not provide channels, movies, series, or subscriptions. Only use playlists you have the right to access.

---

## Architecture

Rust Player keeps its interface in `index.html`, `playback.js`, and the supporting frontend files. Tauri hosts that interface in the operating system WebView and calls the Rust backend for provider networking, playlist parsing, XMLTV, and native player control.

- **Rust backend:** Tauri commands handle Xtream and Stalker requests, M3U parsing, XMLTV, and the local stream proxy.
- **Native playback:** Windows uses Rust to control mpv in the HTML player's video area. macOS and Linux launch the bundled mpv window. Android launches a separate NativeActivity backed by the existing Rust/libmpv player; Tauri passes each playback request in memory.
- **Small UI runtime:** The app uses the operating system WebView instead of bundling Electron. The video decode path stays out of the WebView when the bundled mpv player is available.
- **Fallback:** The HTML playback path remains available for development and unsupported playback formats.

---

## Download

Pre-built binaries and `SHA256SUMS.txt` checksums are attached to each release on the [Releases page](https://github.com/djs122/PULSE-PLAYER/releases).

| Platform | Download | Notes |
| --- | --- | --- |
| **Firestick / Fire TV** | Downloader code: **`6711683`** | Sideload APK with embedded OpenGL / libmpv support. |
| **Android & Android TV** | `.apk` (`aarch64`, `armv7`, `x86_64`) | Native Rust/libmpv runtime is bundled into the matching APK ABI. |
| **Windows** | NSIS installer | Tauri app with the HTML interface and bundled mpv playback runtime. |
| **macOS** | `.dmg` | Bundled mpv opens in its native video window. |
| **Linux** | `.AppImage` / `.deb` | Bundled mpv opens in its native video window. |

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
| Runtime | Tauri v2 + HTML/CSS/JS + Rust | Native Android | Native C | Native C++ |
| UI | System WebView | Native Android | Native | Native |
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

```bash
npm ci
npm test
npm run tauri:dev
```

The GitHub Actions workflow is configured to build separate Windows, macOS, Linux, and Android packages. It bundles mpv with desktop packages and native Rust/libmpv libraries with each Android APK ABI. Push to `RUST-PLAYER` to build artifacts, or run the release workflow manually.

---

## License

Released under the [MIT License](LICENSE). The Windows installer also bundles mpv and its FFmpeg runtime from the upstream Windows build archive.
