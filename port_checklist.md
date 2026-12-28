# Rust Player — port checklist

**Goal:** keep the HTML/CSS/JS interface, Rust backend with native mpv playback. GitHub Actions produces a separate installer for each platform; each package contains only its own runtime.

---

## Done

- [x] Inspect the old HTML UI and behavior from repository history.
- [x] Keep the HTML UI in Tauri and route desktop playback through Rust.
- [x] Add separate GitHub Actions jobs for Windows, macOS, Linux, and Android.
- [x] Add and locally verify the Windows mpv bundling script.
- [x] Verify playlist login/catalog requests and a short headless mpv stream decode.
- [x] Pass all 20 JS tests, Rust `cargo check`, and Rust `cargo test`.
- [x] Fix Rust lint findings, format the backend, and pass Clippy with warnings denied.
- [x] Add formatting, Clippy, and Rust test checks to the GitHub release workflow.
- [x] Compile the existing native mpv Rust crate on Windows and add that check to CI.
- [x] Add the Android Tauri plugin and NativeActivity; send each stream request through Intent extras in memory.
- [x] Add Android CI wiring to build mpv and Rust native libraries for arm64, armv7, and x86_64, then package them into matching APK ABIs.

---

## Still to do

- [ ] **Player controls in fullscreen** — see Section A below.
- [ ] **Windows:** run the release workflow on GitHub; confirm the installer contains mpv and launches playback.
- [ ] **macOS:** fix tauri.conf.json bundle section, verify mpv asset name, and test the `.dmg` playback path — see Section B.
- [ ] **Linux:** test the CI-built mpv bundle and `.AppImage`/`.deb` playback path — see Section C.
- [ ] **Android:** compile the bridge on a Linux/Android runner and verify the APK — see Section D.
- [ ] **Android:** install the APK on a device; test playback, stop, back-key exits fullscreen.
- [ ] **All platforms:** confirm each artifact contains only its platform's files and needs no separate mpv install.
- [ ] **CI publish:** fix upload/download-artifact version mismatch and add SHA256SUMS — see Section E.
- [ ] Rerun final Rust and JS checks after platform wiring is complete.

---

## Current blockers / limits

- Android: no NDK on this PC. Android build and device test need GitHub Actions and a device.
- macOS and Linux: only GitHub runners can validate platform outputs.
- Screenshot comparison pending.

---

## Section A — Player controls visible in fullscreen

**Problem.** On Windows, the embedded mpv child HWND sits above the WebView. Pointer events never reach `#side` or `window`, so `showControls()` in `fullscreen.js` never fires. Controls flash once then disappear and there is no way to exit fullscreen.

### Files to edit

**`src-tauri/src/lib.rs`** — inside the `embedded_player` module (Windows path), while any slot is active, start a background thread that polls `GetCursorPos` every 100 ms and emits a Tauri event when the cursor moves:

```rust
// add inside embedded_player::start(), after spawning the exit-watch thread
{
    let app2 = app.clone();
    let slot2 = slot.clone();
    let handle = slot_handle.clone();
    std::thread::spawn(move || {
        use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;
        use windows::Win32::Foundation::POINT;
        let mut last = POINT { x: -1, y: -1 };
        loop {
            std::thread::sleep(std::time::Duration::from_millis(100));
            // stop when the slot's child is gone
            if handle.lock().map(|g| g.is_none()).unwrap_or(true) { break; }
            let mut pt = POINT { x: 0, y: 0 };
            if unsafe { GetCursorPos(&mut pt).is_ok() } {
                if pt.x != last.x || pt.y != last.y {
                    last = pt;
                    let _ = app2.emit("native-player-pointer-move", ());
                }
            }
        }
    });
}
```

Also add `Win32_UI_Input_KeyboardAndMouse` to the `windows` crate features in `Cargo.toml` if `GetCursorPos` needs it (it lives in `Win32_UI_WindowsAndMessaging` which is already listed — no change needed).

**`fullscreen.js`** — add one block after the existing event listeners (do not change any other UI code):

```js
// Relay cursor movement from the native mpv window (Windows embedded player)
if (window.__TAURI__?.event) {
  window.__TAURI__.event.listen('native-player-pointer-move', showControls);
}
```

Also add the Android TV back-key handler inside the existing `keydown` listener, after the `Escape` block:

```js
if (e.key === 'GoBack' || e.key === 'Back') {
  if (exitExpanded()) e.preventDefault();
}
```

**Exit button z-index.** The `#tv-fullscreen` button must float above the mpv HWND. In the CSS (do not edit `index.html` layout), set:

```css
#tv-fullscreen { position: relative; z-index: 9999; }
```

If the button is inside `#side` and `#side` has a stacking context, also set `z-index: 9999` on `#side` itself when `pulse-expanded` is active.

---

## Section B — macOS port

### `src-tauri/tauri.conf.json`

Add a `macOS` key inside `bundle`:

```json
"macOS": {
  "minimumSystemVersion": "12.0",
  "entitlements": null,
  "exceptionDomain": null,
  "frameworks": [],
  "providerShortName": null,
  "signingIdentity": null
}
```

### `scripts/bundle-mpv-macos.sh`

The asset name `mpv-${tag}-macos-15-${asset_arch}.zip` must match what the upstream `mpv-player/mpv` releases page publishes exactly. Before the next CI run, open [https://github.com/mpv-player/mpv/releases/latest](https://github.com/mpv-player/mpv/releases/latest) and confirm the zip name pattern. If the upstream changed it, update the variable in the script.

### `.github/workflows/tauri-release.yml` — `macos` job

Add before the `tauri:build` step for unsigned community builds:

```yaml
- name: Allow unsigned build
  run: echo "APPLE_SIGNING_IDENTITY=-" >> "$GITHUB_ENV"
```

Without a real Developer ID the `.dmg` triggers a Gatekeeper warning but opens via right-click → Open.

---

## Section C — Linux port

No structural changes needed. The CI job is complete. Two things to check:

1. **mpv build cache.** `bundle-mpv-linux.sh` builds mpv from source every run (~15 min). Add `actions/cache` in the `linux` job keyed on the mpv-build git commit to cut rebuild time.
2. **`libwebkit2gtk-4.1-dev`** is already in the `apt-get` install list. Confirm it stays there for future Ubuntu runner versions.

---

## Section D — Android port

### Signing (optional for sideload builds)

The workflow produces debug-signed APKs. For release signing add repository secrets and update the android job:

```yaml
env:
  ANDROID_KEYSTORE_BASE64: ${{ secrets.ANDROID_KEYSTORE_BASE64 }}
  ANDROID_KEY_ALIAS: ${{ secrets.ANDROID_KEY_ALIAS }}
  ANDROID_KEY_PASSWORD: ${{ secrets.ANDROID_KEY_PASSWORD }}
  ANDROID_STORE_PASSWORD: ${{ secrets.ANDROID_STORE_PASSWORD }}
```

Then change the build command to `--apk --release`.

### Back-key exit

Already covered in Section A (`fullscreen.js` `GoBack`/`Back` key handler).

---

## Section E — GitHub Actions installer publishing

### Fix artifact action version mismatch

`upload-artifact@v7` and `download-artifact@v8` are mismatched. The download step will find no files. Change all four upload steps and the download step to the same major version:

```yaml
# every upload step:
uses: actions/upload-artifact@v4

# the publish job download step:
uses: actions/download-artifact@v4
```

### Add SHA256SUMS

The README promises `SHA256SUMS.txt`. Add this step in the `publish` job before `softprops/action-gh-release`:

```yaml
- name: Generate SHA256SUMS
  run: |
    cd release-files
    find . -type f | sort | xargs sha256sum > SHA256SUMS.txt
```

### Tag/version alignment

Before pushing a release tag, confirm `package.json` and `src-tauri/tauri.conf.json` both have the same version as the tag (e.g. tag `rust-v1.8.2` → version `1.8.2` in both files).
