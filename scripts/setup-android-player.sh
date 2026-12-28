#!/usr/bin/env bash
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
android="${1:-$root/src-tauri/gen/android/app/src/main}"
java="$android/java/com/pulse/rustplayer"
manifest="$android/AndroidManifest.xml"

[[ -f "$manifest" ]] || { echo "Run tauri android init before Android player setup" >&2; exit 1; }
mkdir -p "$java"
cp "$root/src-tauri/android/MpvPlugin.kt" "$root/src-tauri/android/MpvNativeActivity.kt" "$java/"

python3 - "$manifest" <<'PY'
from pathlib import Path
import sys

path = Path(sys.argv[1])
text = path.read_text(encoding="utf-8")
name = "com.pulse.rustplayer.MpvNativeActivity"
if name not in text:
    activity = '''
        <activity
            android:name="com.pulse.rustplayer.MpvNativeActivity"
            android:configChanges="orientation|keyboardHidden|keyboard|screenSize|screenLayout|smallestScreenSize|uiMode"
            android:exported="false"
            android:process=":player"
            android:theme="@android:style/Theme.Material.NoActionBar">
            <meta-data android:name="android.app.lib_name" android:value="rust_player_native" />
        </activity>
'''
    if "</application>" not in text:
        raise SystemExit("Android manifest has no application element")
    text = text.replace("</application>", activity + "    </application>", 1)
    path.write_text(text, encoding="utf-8")
PY
