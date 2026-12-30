# Third-Party Notices

Rust Player's own source code is licensed under the MIT License in `LICENSE`.

## FFmpeg (Windows release builds)

The 64-bit Windows release bundles shared FFmpeg libraries built for FFmpeg
branch `n9.0.2` at commit `7adfbe40dcde598f93a6963d2f7b22cd75202ccc`
(`n9.0.2-39-g7adfbe40dc`) by the FFmpeg-Builds project:

- Immutable release tag: `autobuild-2026-10-31-12-59`
- Archive: `ffmpeg-n9.0.2-39-g7adfbe40dc-win64-lgpl-shared-9.0.zip`
- Archive SHA-256: `e907b01fa4783913151237e37df2a10fa97d99a1598a021bf59d4ae62ffed4c0`
- FFmpeg source: <https://github.com/FFmpeg/FFmpeg/tree/7adfbe40dcde598f93a6963d2f7b22cd75202ccc>
- Build scripts: <https://github.com/BtbN/FFmpeg-Builds/tree/5031c6f1082414e53688d39e521849905071070d>

The 32-bit Windows release compiles the same pinned FFmpeg commit from source
using `scripts/build-ffmpeg-windows32.sh` with MSVC, statically links it into
the playback engine, and uses Windows SChannel for TLS. The exact corresponding
source snapshots are verified by SHA-256 and attached to the same GitHub release
as the Windows installers:

- `ffmpeg-source-7adfbe40dc.tar.gz` — FFmpeg commit `7adfbe40dcde598f93a6963d2f7b22cd75202ccc`
  — SHA-256 `4babda050dcfccb1194dd2a9e75b5e5ec1aa33b3e99d4f6a7106b6337b6b4a0c`
- `ffmpeg-builds-5031c6f1.tar.gz` — FFmpeg-Builds commit
  `5031c6f1082414e53688d39e521849905071070d`
  — SHA-256 `3d82bbb1dd436116034bb4d945245e5550dff0d89db0094e9af90382527c2c17`

The rolling FFmpeg-Builds `latest` release and mutable branch archives are not
used for the Windows build.

The LGPL build is used so the bundled libraries are distributed under the GNU
Lesser General Public License, version 2.1 or later. A copy of the LGPL v2.1
license text is included at `licenses/FFmpeg-LGPLv2.1.txt` and is installed next
to the bundled playback engine. The corresponding FFmpeg source archive and
build-script snapshot are attached to the same GitHub release as the Windows
installer and can also be obtained from the source links above.

FFmpeg is a trademark of Fabrice Bellard, originator of the FFmpeg project.

## FFmpeg (macOS and Linux release builds)

The macOS and Linux release builds compile FFmpeg from source at commit
`74e4393595cf2b5857f0da925c4e0dd74ea306e5` (tag `n9.1`) using
`scripts/build-ffmpeg.sh` and link it statically into the playback engine.
Those builds use FFmpeg's LGPL configuration. The LGPL v2.1 license text is
installed alongside the bundled playback engine, and the corresponding source
is available at
<https://github.com/FFmpeg/FFmpeg/tree/74e4393595cf2b5857f0da925c4e0dd74ea306e5>.

## libmpv / mpv

The native player integrations load or bundle mpv/libmpv:

- Android packages libmpv built by `mpv-android` from the pinned revision in
  `scripts/package-android-native-player.sh`.
- macOS/Linux bundling scripts fetch mpv from
  <https://github.com/mpv-player/mpv> and related build projects.
- Windows fallback bundling uses FFmpeg/libmpv only when present; the primary
  Windows playback engine is the Rust FFmpeg engine above.

mpv is licensed under GPLv2-or-later (or LGPLv2.1-or-later where built without
GPL components); FFmpeg libraries are licensed under their respective LGPL/GPL
terms. Distributors should keep the upstream license texts and corresponding
source links available alongside these binaries.

## Other Rust and JavaScript dependencies

Rust, Tauri, and npm dependencies retain their own licenses as declared in
`Cargo.lock`, `package-lock.json`, and the respective crate/package metadata.
