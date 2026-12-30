#!/usr/bin/env bash
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
android="${1:-$root/src-tauri/gen/android/app/src/main}"
java="$android/java/com/pulse/rustplayer"
manifest="$android/AndroidManifest.xml"
res="$android/res"
icons="$root/src-tauri/icons/android"

[[ -f "$manifest" ]] || { echo "Run tauri android init before Android player setup" >&2; exit 1; }
[[ -d "$res" ]] || { echo "Android resource directory is missing" >&2; exit 1; }
[[ -d "$icons" ]] || { echo "Android icon resources are missing from src-tauri/icons/android" >&2; exit 1; }

# Tauri's android init uses the stock template icon. Replace it with Rust Player's icons,
# including the adaptive icon foreground/background and legacy launcher PNGs.
cp -R "$icons/." "$res/"
mkdir -p "$java"
cp "$root/src-tauri/android/MpvPlugin.kt" "$root/src-tauri/android/MpvNativeActivity.kt" "$java/"

# Translucent overlay theme so the native player can sit above the app's video
# placeholder (PiP) and expand to fullscreen without exposing a black backdrop.
cat > "$res/values/player_theme.xml" <<'XML'
<?xml version="1.0" encoding="utf-8"?>
<resources>
    <style name="Theme.RustPlayer.PlayerOverlay" parent="@android:style/Theme.Material.NoActionBar">
        <item name="android:windowIsTranslucent">true</item>
        <item name="android:windowBackground">@android:color/transparent</item>
        <item name="android:windowIsFloating">false</item>
        <item name="android:windowNoTitle">true</item>
        <item name="android:windowActionBar">false</item>
        <item name="android:windowAnimationStyle">@null</item>
        <item name="android:backgroundDimEnabled">false</item>
        <item name="android:windowDisablePreview">true</item>
    </style>
</resources>
XML

python3 - "$manifest" <<'PY'
from pathlib import Path
import sys

path = Path(sys.argv[1])
text = path.read_text(encoding="utf-8")
icon = 'android:icon="@mipmap/ic_launcher"'
round_icon = 'android:roundIcon="@mipmap/ic_launcher_round"'
if 'android:roundIcon=' not in text and icon in text:
    text = text.replace(icon, icon + '\n        ' + round_icon, 1)
name = "com.pulse.rustplayer.MpvNativeActivity"
if name not in text:
    activity = '''
        <activity
            android:name="com.pulse.rustplayer.MpvNativeActivity"
            android:configChanges="orientation|keyboardHidden|keyboard|screenSize|screenLayout|smallestScreenSize|uiMode"
            android:exported="false"
            android:process=":player"
            android:theme="@style/Theme.RustPlayer.PlayerOverlay">
            <meta-data android:name="android.app.lib_name" android:value="rust_player_native" />
        </activity>
'''
    if "</application>" not in text:
        raise SystemExit("Android manifest has no application element")
    text = text.replace("</application>", activity + "    </application>", 1)
text = text.replace(
    'android:theme="@android:style/Theme.Material.NoActionBar"',
    'android:theme="@style/Theme.RustPlayer.PlayerOverlay"',
)
path.write_text(text, encoding="utf-8")
PY