<p align="center">
  <img src="logo.svg" width="96" height="96" alt="Rust Player logo">
</p>

<h1 align="center">Rust Player</h1>

<p align="center">
  A fast, lightweight, open-source IPTV player powered by <strong>Rust (Tauri v2)</strong> — built for Windows, macOS, Linux, Android, and Fire TV.
</p>

<p align="center">
  <strong>No Electron bloat. No ads. No subscriptions. No paywalls. Just your playlists.</strong>
</p>

<p align="center">
  <img src="docs/pulse-player-home.png" alt="Rust Player home screen" width="760">
</p>

> **Note:** Rust Player is a media player only. It does not provide any channels, movies, series, or subscriptions. You need your own Xtream Codes, M3U/M3U8, or Stalker Portal account from a provider, and you should only watch content you have the right to access.

---

## Download

Get the latest **Rust Player** release from the [Releases page](https://github.com/djs122/PULSE-PLAYER/releases):

| Platform | Download | Notes |
| --- | --- | --- |
| **Firestick / Fire TV** | Downloader code: **`6711683`** | Install *Downloader by AFTVnews*, enter **6711683**, and install the APK. Requires Fire OS (not Vega OS). |
| **Android & Android TV** | [`.apk` (arm64, armv7, x86_64)](https://github.com/djs122/PULSE-PLAYER/releases) | Works on phones, tablets, and Android TV. Allow installing from unknown sources if prompted. |
| **Windows** | [`.exe` / `.msi` installer](https://github.com/djs122/PULSE-PLAYER/releases) | Native Rust (Tauri v2) installer — tiny download and low RAM usage. |
| **macOS** | [`.dmg`](https://github.com/djs122/PULSE-PLAYER/releases) | Drag Rust Player to Applications. |
| **Linux** | [`.AppImage` / `.deb`](https://github.com/djs122/PULSE-PLAYER/releases) | Run the AppImage or install the `.deb` package. |

*Unsigned desktop builds may show a Windows SmartScreen or macOS Gatekeeper warning on first launch — always verify you downloaded from the official GitHub Releases page.*

---

## Getting Started

1. Open Rust Player and select **Add playlist**.
2. Choose **Xtream Codes**, **M3U / M3U8 (URL or file)**, or **Stalker Portal (MAC)**.
3. Enter your provider’s details (or import a local `.m3u` / `.m3u8` file) and select **Save and connect**.
4. Pick **Live TV**, **Movies**, or **Series** from the Home screen and start watching.

---

## Features

- **Powered by Rust (Tauri v2)** — Native compiled Rust shell using each device's built-in WebView for dramatically smaller downloads, faster startup, and lower RAM usage than Electron apps.
- **Cross-Platform Experience** — One unified, clean interface across **Windows, macOS, Linux, Android phones/tablets, Android TV, and Fire TV**.
- **Live TV, Movies & Series** — Browse your full catalog from **Xtream Codes**, **M3U/M3U8 URL or local file**, or **Stalker Portal (MAC)** with instant category filtering and search.
- **Smart Auto-Reconnecting Playback** — Automatically retries dropped streams across Live TV, Movies, and Series, supporting **HLS**, **MPEG-TS**, **HTTP-FLV**, **MPEG-DASH**, direct video, and **RTSP** (Android/Fire TV), with automatic format switching after 5 consecutive failures.
- **True Full-Screen Mode** — Distraction-free full-screen playback across desktop, mobile, and TV. On Fire TV and Android TV, press **Back** on the remote to exit cleanly.
- **Multi-View (2 or 4 Streams)** — Watch up to 4 live channels at once on desktop and mobile with independent audio selection (**Listen**), channel swapping, and quick exit back to single view.
- **TV-Optimized Navigation** — Built for remotes and D-pads with smooth animations, automatic focus jump to channels when selecting a category, and fast category-by-category loading on TV boxes.
- **Multiple Playlists & Health Checks** — Save, edit, and switch between multiple accounts easily. At startup, Rust Player checks each saved server and shows whether the login is connected, rejected, or unreachable.
- **Program Guide (EPG) & Custom XMLTV** — Automatically loads Xtream programme tables and short EPGs, falls back to provider XMLTV, and supports adding your own custom XMLTV URL.
- **Parental Controls & Privacy Options** — Lock adult categories with a 4-digit PIN, hide unwanted categories, manage viewing history per section, and toggle 12-hour or 24-hour time format.

---

## How Rust Player Compares

| Feature | Rust Player | TiviMate | IPTV Smarters Pro | VLC | Kodi |
| --- | :---: | :---: | :---: | :---: | :---: |
| **Native Rust (Tauri v2) shell** | **Yes** | No | No | No (C) | No (C++) |
| **Free with no paywall / ads** | **Yes** | Limited (paid Pro) | Ads / paid tiers | Yes | Yes |
| **Open-source** | **Yes (MIT)** | No | No | Yes | Yes |
| **Windows, macOS & Linux** | **Native app** | No (Android only) | Limited / dated | Yes | Yes |
| **Android, Android TV & Fire TV** | **Yes** | Yes | Yes | Yes | Yes |
| **Xtream, M3U & Stalker (MAC)** | **Yes** | Yes | Yes | No | Add-on required |
| **Multi-view (2 or 4 channels)** | **Free** | Paid Pro | Limited | No | No |
| **Auto-reconnect & format switch** | **Yes (HLS ↔ TS ↔ FLV)** | Partial | Manual | No | Add-on dependent |
| **Startup playlist health checks** | **Yes** | No | No | No | No |
| **Clean, clutter-free UI** | **Yes** | Good | Cluttered | Basic | Complex setup |

### Why Rust Player is better

- **Lighter and faster:** Built on **Rust (Tauri v2)** instead of Electron — smaller downloads, faster launch, and significantly lower RAM usage.
- **Zero lock-in, zero upsells:** Features like multi-view, playlist editing, multiple accounts, and parental PINs are included free — not locked behind a Pro subscription like TiviMate or wrapped in ads like IPTV Smarters.
- **Every device, one player:** Unlike TiviMate (Android-only), Rust Player runs natively on **Windows, macOS, Linux, Android, and Fire TV** with the same clean layout and controls.
- **Faster setup than Kodi & VLC:** No add-ons, M3U wrangling, or confusing skins — add your Xtream, M3U, or Stalker login and watch in seconds.

---

## Privacy & Security

Use `https://` provider URLs whenever your provider supports them. Playlist details are stored locally on your device only and are never sent to Rust Player servers — Rust Player connects directly to the provider you configure.

---

## License

Released under the [MIT License](LICENSE). Powered by Rust (Tauri v2), hls.js, mpegts.js, and IBM Plex fonts.
