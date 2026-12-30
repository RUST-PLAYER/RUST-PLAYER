<p align="center">
  <img src="logo.svg" width="112" height="112" alt="Rust Player logo">
</p>

<h1 align="center">Rust Player</h1>

<p align="center">
  <a href="https://github.com/RUST-PLAYER/RUST-PLAYER/releases/latest"><img src="https://img.shields.io/github/v/release/RUST-PLAYER/RUST-PLAYER?label=latest%20release&color=2f81f7" alt="Latest release"></a>
  <a href="LICENSE"><img src="https://img.shields.io/github/license/RUST-PLAYER/RUST-PLAYER?color=2f81f7" alt="MIT License"></a>
  <img src="https://img.shields.io/badge/platform-Windows%20%7C%20macOS%20%7C%20Linux%20%7C%20Android-2f81f7" alt="Windows, macOS, Linux, and Android">
  <img src="https://img.shields.io/badge/UI-Tauri%20v2-24c8db" alt="Tauri v2">
</p>

<p align="center">
  <strong>Native IPTV player for Windows, macOS, Linux, Android TV, and Fire TV.</strong><br>
  Xtream Codes · M3U/M3U8 · Stalker Portal · EPG · Native Rust/FFmpeg/libmpv playback
</p>

<p align="center">
  <a href="https://github.com/RUST-PLAYER/RUST-PLAYER/releases/latest"><b>Download latest release</b></a>
  ·
  <a href="#getting-started">Getting started</a>
  ·
  <a href="#architecture">Architecture</a>
  ·
  <a href="#building-from-source">Build from source</a>
</p>

<p align="center">
  <img src="docs/pulse-player-home.png" alt="Rust Player home screen" width="800">
</p>

> **Disclaimer:** Rust Player is a media player only. It does not provide channels, movies, series, or subscriptions. Only use playlists you have the right to access.

---

## Highlights

- **Provider support:** Xtream Codes, M3U/M3U8 (URL or local file), and Stalker Portal (MAC).
- **Native playback:** Windows uses the bundled Rust/FFmpeg playback engine; macOS and Linux use bundled mpv; Android uses native libmpv with OpenGL. Video is never decoded in the WebView, and there is no browser `<video>` playback path.
- **Live TV, Movies, and Series:** Browse provider catalogs, search, hide categories, and protect adult categories with a parental PIN.
- **EPG and catch-up:** Xtream and XMLTV programme guides with current and upcoming programme details.
- **Multi-view:** Watch multiple streams at once in embedded GL layouts on supported platforms.
- **Resilient streaming:** Startup playlist health checks, automatic reconnect, and HLS ↔ TS / FLV → HLS format switching.
- **Remote-friendly UI:** Full-screen playback, keyboard/mouse controls, and Android TV / Fire TV D-pad navigation.
- **Security-conscious networking:** Local/private network and plain-HTTP connections require explicit per-playlist consent; redirects and destinations are revalidated; provider credentials and playlist data stay on your device.
- **Small footprint:** Tauri v2 hosts the original HTML/CSS/JavaScript interface in the operating system WebView instead of bundling Electron.

<p align="center">
  <img src="docs/rust-player-browse.png" alt="Rust Player live TV browser and playback controls" width="800">
</p>

---

## Download

Pre-built binaries, source archives, and `SHA256SUMS.txt` checksums are attached to each release on the [Releases page](https://github.com/RUST-PLAYER/RUST-PLAYER/releases).

| Platform | Download | Notes |
| --- | --- | --- |
| **Firestick / Fire TV** | Downloader code: **`6711683`** | Sideload APK with embedded OpenGL / libmpv support. |
| **Android & Android TV** | One universal `.apk` (contains `arm64-v8a`, `armeabi-v7a`, `x86`, `x86_64`) | Android automatically installs the native Rust/libmpv runtime matching the device ABI. |
| **Windows** | One universal NSIS installer (auto-detects x64 vs x86) | Installs the matching native Tauri app and bundled Rust/FFmpeg playback runtime. |
| **macOS** | Universal `.dmg` and `.pkg` (Apple Silicon arm64 + Intel x86_64) | One universal app and playback engine; macOS loads the matching architecture slice. |
| **Linux** | Universal `.run` installer (auto-detects x86_64 vs aarch64) | Runs the matching embedded AppImage for the host architecture. |

Verify downloads against `SHA256SUMS.txt` from the same release.

---

## Getting Started

1. Open Rust Player and select **Add playlist**.
2. Choose **Xtream Codes**, **M3U / M3U8 (URL or local file)**, or **Stalker Portal (MAC)**.
3. Enter your provider details and select **Save and connect**.
4. Confirm local-network or plain-HTTP access only if your playlist server requires it.
5. Browse **Live TV**, **Movies**, or **Series** from the Home screen.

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

## Architecture

Rust Player keeps its interface in `index.html` and the supporting frontend files. Tauri hosts that interface in the operating system WebView and calls the Rust backend for provider networking, playlist parsing, XMLTV, and native player control.

- **Rust backend:** Tauri commands handle Xtream and Stalker requests, M3U parsing, XMLTV, the local stream proxy, and network-policy enforcement.
- **Native playback:** Windows uses the Rust/FFmpeg playback engine. macOS and Linux launch the bundled mpv window. Android launches a separate `NativeActivity` backed by the native Rust/libmpv player; Tauri passes each playback request in memory.
- **Small UI runtime:** The app uses the operating system WebView instead of bundling Electron. Video is never decoded in the WebView.
- **No browser playback:** All video goes through the native player. If it is missing, the app shows an error.

---

## Privacy & Security

- Rust Player does not provide channels or subscriptions and only connects to servers you configure.
- Local/private network and unencrypted HTTP access require explicit per-playlist consent. Redirect destinations are revalidated, and unpinnable fallback hosts fail closed.
- Playlist data and credentials stay on your device. Passwords are only saved when you opt in, and the UI warns that saved passwords are stored unencrypted locally.
- Release artifacts are published with `SHA256SUMS.txt`; third-party licenses and corresponding source links are recorded in [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
- When the optional VirusTotal scan is enabled with a `VIRUSTOTAL_API_KEY` repository secret, each release gets a VirusTotal results table appended to its GitHub release notes and workflow summary.

---

## Building from Source

```bash
npm ci
npm test
npm run tauri:dev
```

The GitHub Actions workflow builds universal packages that select the matching architecture automatically: one Android APK containing `arm64-v8a`, `armeabi-v7a`, `x86`, and `x86_64`; one Windows installer that detects x64 vs x86; one macOS universal DMG/PKG with arm64 and x86_64 slices for both the app and playback engine; and one Linux `.run` installer containing x86_64 and aarch64 AppImages. It bundles native Rust/FFmpeg playback on desktop and native Rust/libmpv libraries for every Android ABI. Push to `RUST-PLAYER` to build artifacts, run the release workflow manually, or push a `rust-v*` tag to publish a GitHub release.

---

## License

Rust Player's own source code is released under the [MIT License](LICENSE). Bundled FFmpeg and mpv/libmpv components remain under their respective licenses; see [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) and the files in `licenses/`.
