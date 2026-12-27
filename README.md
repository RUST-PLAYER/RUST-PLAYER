<p align="center">
  <img src="logo.svg" width="96" height="96" alt="Rust Player logo">
</p>

<h1 align="center">Rust Player</h1>

<p align="center">
  Open-source IPTV player for Xtream Codes, M3U/M3U8, and Stalker Portals — built with a <strong>Rust (Tauri v2)</strong> shell for Windows, macOS, Linux, Android, and Fire TV.
</p>

<p align="center">
  <img src="docs/pulse-player-home.png" alt="Rust Player home screen" width="760">
</p>

> **Disclaimer:** Rust Player is a media player only. It does not provide channels, movies, series, or subscriptions. Only use playlists you have the right to access.

---

## Architecture

Rust Player uses a **Rust (Tauri v2)** native shell with each platform's built-in WebView (`WebView2`, `WebKit`, `WebKitGTK`, `Android System WebView`) instead of bundling Electron/Chromium.

- **Playback (desktop):** Video and audio play through **mpv embedded directly inside the app window** (`--wid`), including HEVC/H.265, AC3/E-AC3, and DTS. The Windows installer bundles mpv, so no separate install is required; single-view and multi-view both use embedded mpv on Windows.
- **Playback (mobile/TV):** Browser MSE playback via `hls.js`, `mpegts.js`, and optional `dashjs` (`HLS`, `MPEG-TS`, `HTTP-FLV`, `MPEG-DASH`, and direct video), plus a Media3 **ExoPlayer** activity on Android / Fire TV.

---

## Download

Pre-built binaries and `SHA256SUMS.txt` checksums are attached to each release on the [Releases page](https://github.com/djs122/PULSE-PLAYER/releases).

| Platform | Download | Notes |
| --- | --- | --- |
| **Firestick / Fire TV** | Downloader code: **`6711683`** | Open *Downloader by AFTVnews*, enter **6711683**, and install the APK. Requires Fire OS (not Vega OS). |
| **Android & Android TV** | `.apk` (`aarch64`, `armv7`, `x86_64`) | Sideload on phones, tablets, or Android TV. |
| **Windows** | `.exe` / `.msi` | x64 Tauri v2 installer. |
| **macOS** | `.dmg` | Drag Rust Player to Applications. |
| **Linux** | `.AppImage` / `.deb` | Run the AppImage or install the `.deb` package. |

Desktop builds are currently unsigned, so Windows SmartScreen or macOS Gatekeeper may display a warning on first launch. Verify downloads against `SHA256SUMS.txt` on the release page.

---

## Getting Started

1. Open Rust Player and select **Add playlist**.
2. Choose **Xtream Codes**, **M3U / M3U8 (URL or local file)**, or **Stalker Portal (MAC)**.
3. Enter your provider details (or import a `.m3u` / `.m3u8` file) and select **Save and connect**.
4. Browse **Live TV**, **Movies**, or **Series** from the Home screen.

---

## Feature Matrix

| Feature | Rust Player | TiviMate | VLC | Kodi |
| --- | :---: | :---: | :---: | :---: |
| License | MIT (open-source) | Proprietary | GPL (open-source) | GPL (open-source) |
| Price / ads | Free, no ads | Free tier + paid Pro | Free, no ads | Free, no ads |
| Runtime | Rust (Tauri v2) + WebView | Native Android | Native C | Native C++ |
| Desktop (Win / macOS / Linux) | Yes | No | Yes | Yes |
| Android / Android TV / Fire TV | Yes | Yes | Yes | Yes |
| Xtream Codes / M3U / Stalker | Yes | Yes | M3U only | Via add-on |
| Multi-view (2 or 4 streams) | Included | Paid Pro | No | No |
| EPG (Xtream + XMLTV) | Yes | Yes | No | Via add-on |
| Auto-reconnect & format switch | Yes (`HLS ↔ TS`, `FLV → HLS`) | Partial | No | Add-on dependent |
| Startup playlist health checks | Yes | No | No | No |
| Full-screen + remote D-pad nav | Yes | Yes | Basic | Yes |
| Parental PIN & hidden categories | Yes | Yes | No | Yes |

### Current Limitations

- Windows desktop uses the bundled embedded mpv player. macOS/Linux desktop and mobile/TV builds still use WebView playback; HEVC/H.265, AC3/E-AC3, and DTS on macOS/Linux may require an installed `mpv` or `vlc`.
- Desktop and Android builds are unsigned in public CI releases.
- Credentials are stored locally in WebView storage; prefer `https://` provider URLs where supported.

---

## License

Released under the [MIT License](LICENSE). Uses Tauri v2, `hls.js`, `mpegts.js`, and IBM Plex fonts.
