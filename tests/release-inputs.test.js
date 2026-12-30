const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');

const root = path.join(__dirname, '..');
const workflow = fs.readFileSync(path.join(root, '.github/workflows/tauri-release.yml'), 'utf8');
const notices = fs.readFileSync(path.join(root, 'THIRD_PARTY_NOTICES.md'), 'utf8');
const ffmpegBuildScript = fs.readFileSync(path.join(root, 'scripts/build-ffmpeg.sh'), 'utf8');

function jobEnvironment(jobName) {
  const lines = workflow.split(/\r?\n/);
  const jobStart = lines.findIndex((line) => line === `  ${jobName}:`);
  assert.ok(jobStart >= 0, `${jobName} job not found`);
  const envStart = lines.findIndex((line, index) => index > jobStart && line === '    env:');
  assert.ok(envStart >= 0, `${jobName} job env block not found`);
  const env = {};
  for (let index = envStart + 1; index < lines.length; index += 1) {
    const line = lines[index];
    if (/^ {4}\S/.test(line)) break;
    const match = line.match(/^ {6}([A-Z0-9_]+):\s*(\S.*?)\s*$/);
    if (match) env[match[1]] = match[2];
  }
  return env;
}

function windowsEnvironment() {
  return jobEnvironment('windows');
}

function windows32EngineEnvironment() {
  return jobEnvironment('windows32-engine');
}

test('Windows FFmpeg release inputs are immutable and checksummed', () => {
  const env = windowsEnvironment();
  for (const key of [
    'FFMPEG_RELEASE_TAG',
    'FFMPEG_COMMIT',
    'FFMPEG_BUILDS_COMMIT',
    'FFMPEG_ARCHIVE_URL',
    'FFMPEG_ARCHIVE_SHA256',
    'FFMPEG_SOURCE_URL',
    'FFMPEG_SOURCE_SHA256',
    'FFMPEG_BUILDS_SOURCE_URL',
    'FFMPEG_BUILDS_SOURCE_SHA256'
  ]) {
    assert.ok(env[key], `missing windows env value: ${key}`);
  }

  assert.match(env.FFMPEG_RELEASE_TAG, /^autobuild-\d{4}-\d{2}-\d{2}-\d{2}-\d{2}$/);
  const releaseDate = env.FFMPEG_RELEASE_TAG.match(/^autobuild-(\d{4}-\d{2}-\d{2})-/)?.[1];
  assert.ok(releaseDate, 'release tag must include a date');
  assert.ok(
    releaseDate <= '2026-11-27',
    `Windows FFmpeg release ${releaseDate} must not postdate the 2026-11-27 audit cutoff`
  );
  assert.match(env.FFMPEG_COMMIT, /^[0-9a-f]{40}$/);
  assert.match(env.FFMPEG_BUILDS_COMMIT, /^[0-9a-f]{40}$/);
  assert.match(env.FFMPEG_ARCHIVE_SHA256, /^[0-9A-Fa-f]{64}$/);
  assert.match(env.FFMPEG_SOURCE_SHA256, /^[0-9A-Fa-f]{64}$/);
  assert.match(env.FFMPEG_BUILDS_SOURCE_SHA256, /^[0-9A-Fa-f]{64}$/);

  const expectedArchiveUrl =
    `https://github.com/BtbN/FFmpeg-Builds/releases/download/${env.FFMPEG_RELEASE_TAG}/` +
    `ffmpeg-n9.0.2-39-g${env.FFMPEG_COMMIT.slice(0, 10)}-win64-lgpl-shared-9.0.zip`;
  assert.equal(env.FFMPEG_ARCHIVE_URL, expectedArchiveUrl);
  assert.equal(
    env.FFMPEG_SOURCE_URL,
    `https://github.com/FFmpeg/FFmpeg/archive/${env.FFMPEG_COMMIT}.tar.gz`
  );
  assert.equal(
    env.FFMPEG_BUILDS_SOURCE_URL,
    `https://github.com/BtbN/FFmpeg-Builds/archive/${env.FFMPEG_BUILDS_COMMIT}.tar.gz`
  );

  assert.doesNotMatch(env.FFMPEG_ARCHIVE_URL, /\/latest\//i);
  assert.doesNotMatch(
    workflow,
    /https:\/\/[^\s"'`]+(?:releases\/download\/latest|archive\/refs\/(?:heads|tags))/i
  );
  assert.match(workflow, /FFmpeg archive URL must use an immutable dated autobuild release/);
  assert.match(workflow, /Refusing mutable latest FFmpeg archive URL/);
  assert.match(workflow, /FFmpeg archive SHA-256 is missing or invalid/);
  assert.match(workflow, /FFmpeg source archive SHA-256 mismatch/);
  assert.match(workflow, /FFmpeg-Builds source archive SHA-256 mismatch/);

  const ffmpegSourceName = `ffmpeg-source-${env.FFMPEG_COMMIT.slice(0, 10)}.tar.gz`;
  const buildsSourceName = `ffmpeg-builds-${env.FFMPEG_BUILDS_COMMIT.slice(0, 8)}.tar.gz`;
  assert.ok(workflow.includes(ffmpegSourceName));
  assert.ok(workflow.includes(buildsSourceName));

  assert.ok(notices.includes(env.FFMPEG_RELEASE_TAG));
  assert.ok(notices.includes(env.FFMPEG_COMMIT));
  assert.ok(notices.includes(env.FFMPEG_BUILDS_COMMIT));
  assert.ok(notices.includes(ffmpegSourceName));
  assert.ok(notices.includes(buildsSourceName));
  const noticesLower = notices.toLowerCase();
  assert.ok(noticesLower.includes(env.FFMPEG_ARCHIVE_SHA256.toLowerCase()));
  assert.ok(noticesLower.includes(env.FFMPEG_SOURCE_SHA256.toLowerCase()));
  assert.ok(noticesLower.includes(env.FFMPEG_BUILDS_SOURCE_SHA256.toLowerCase()));
  assert.ok(notices.includes(expectedArchiveUrl.split('/').pop()));
});

test('macOS/Linux FFmpeg source is pinned to a full commit and verified', () => {
  const match = ffmpegBuildScript.match(/FFMPEG_COMMIT="([0-9a-f]{40})"/);
  assert.ok(match, 'build-ffmpeg.sh must declare a full commit SHA');
  const commit = match[1];

  assert.doesNotMatch(ffmpegBuildScript, /FFMPEG_TAG|--branch/);
  assert.match(ffmpegBuildScript, /fetch --depth 1 origin "\$FFMPEG_COMMIT"/);
  assert.match(ffmpegBuildScript, /actual_commit="\$\(git rev-parse HEAD\)"/);
  assert.match(ffmpegBuildScript, /if \[\[ "\$actual_commit" != "\$FFMPEG_COMMIT" \]\]/);
  assert.match(ffmpegBuildScript, /FFmpeg checkout mismatch/);

  assert.ok(notices.includes(commit));
  assert.ok(notices.includes(`https://github.com/FFmpeg/FFmpeg/tree/${commit}`));
  assert.ok(notices.includes('tag `n9.1`'));
  assert.doesNotMatch(notices, /FFmpeg\/FFmpeg\/tree\/n9\.1/);
});

test('Android release signing uses configured repository secrets and fails closed', () => {
  for (const secret of [
    'PULSE_ANDROID_KEYSTORE_BASE64',
    'PULSE_ANDROID_STORE_PASSWORD',
    'PULSE_ANDROID_KEY_PASSWORD',
    'PULSE_ANDROID_KEY_ALIAS'
  ]) {
    assert.ok(workflow.includes(`secrets.${secret}`), `workflow must reference repository secret ${secret}`);
  }
  assert.match(workflow, /Release tags require PULSE_ANDROID_KEYSTORE_BASE64/);
  assert.match(workflow, /--ks-pass env:KEYSTORE_PASSWORD/);
  assert.match(workflow, /--key-pass env:KEY_PASSWORD/);
  assert.match(workflow, /apksigner" verify --verbose/);
  assert.match(workflow, /path: dist\/\*\.apk/);
  assert.doesNotMatch(workflow, /secrets\.ANDROID_/);
});

test('release workflow can report VirusTotal results after publishing', () => {
  assert.match(workflow, /^  virustotal:/m);
  assert.match(workflow, /needs: publish/);
  assert.match(workflow, /secrets\.VIRUSTOTAL_API_KEY/);
  assert.match(workflow, /RELEASE_TAG: \$\{\{ github\.ref_name \}\}/);
});

test('release checksums are generated safely for filenames containing spaces', () => {
  assert.match(workflow, /find \. -type f ! -name 'SHA256SUMS\.txt' -print0 \| sort -z \| xargs -0 sha256sum > SHA256SUMS\.txt/);
  assert.doesNotMatch(workflow, /find \. -type f \| sort \| xargs sha256sum/);
});

test('Android release builds one universal APK containing every ABI', () => {
  const packageScript = fs.readFileSync(
    path.join(root, 'scripts/package-android-native-player.sh'),
    'utf8'
  );
  assert.match(
    workflow,
    /npm run tauri -- android build --apk --target aarch64 armv7 i686 x86_64/
  );
  assert.doesNotMatch(workflow, /android build --apk[^\n]*--split-per-abi/);
  assert.match(workflow, /targets: aarch64-linux-android,armv7-linux-androideabi,i686-linux-android,x86_64-linux-android/);
  assert.match(workflow, /rm -rf src-tauri\/gen\/android\/app\/build\/outputs\/apk/);
  for (const arch of ['arm64', 'armv7l', 'x86', 'x86_64']) {
    assert.match(packageScript, new RegExp(`for arch in [^\\n]*\\b${arch}\\b`));
  }
  for (const abi of ['arm64-v8a', 'armeabi-v7a', 'x86', 'x86_64']) {
    assert.match(packageScript, new RegExp(`copy_runtime \\S+ ${abi}`));
    assert.ok(workflow.includes(`lib/$abi/`), `universal APK verification missing ${abi}`);
  }
  assert.ok(workflow.includes('rust-player-android-universal.apk'));
});

test('Windows releases build 32-bit and 64-bit installers with pinned FFmpeg', () => {
  const env32 = windows32EngineEnvironment();
  const env64 = windowsEnvironment();
  assert.equal(env32.FFMPEG_COMMIT, env64.FFMPEG_COMMIT);
  assert.equal(env32.FFMPEG_SOURCE_URL, env64.FFMPEG_SOURCE_URL);
  assert.equal(env32.FFMPEG_SOURCE_SHA256, env64.FFMPEG_SOURCE_SHA256);
  assert.match(env32.FFMPEG_COMMIT, /^[0-9a-f]{40}$/);
  assert.match(env32.FFMPEG_SOURCE_SHA256, /^[0-9A-Fa-f]{64}$/);

  assert.match(workflow, /^  windows32-engine:/m);
  assert.match(workflow, /^  windows32:/m);
  assert.match(workflow, /targets: i686-pc-windows-msvc/);
  assert.match(workflow, /--target i686-pc-windows-msvc --bundles nsis/);
  assert.match(workflow, /--features ffmpeg-static/);
  assert.match(workflow, /BINDGEN_EXTRA_CLANG_ARGS: --target=i686-pc-windows-msvc/);
  const vendoredFfmpegSys = fs.readFileSync(
    path.join(root, 'engine/vendor/ffmpeg-sys-next/build.rs'),
    'utf8'
  );
  assert.match(vendoredFfmpegSys, /Order matters for static linking/);
  assert.match(vendoredFfmpegSys, /name: "avutil",\s+is_feature: false,\s+\},\s+\];/);
  const vendoredVulkan = fs.readFileSync(
    path.join(root, 'engine/vendor/ffmpeg-sys-next/hwcontext_stubs/vulkan/vulkan.h'),
    'utf8'
  );
  assert.match(vendoredVulkan, /sizeof\(void \*\) == 8 \? 240 : 228/);
  assert.match(workflow, /dist\\rust-player-windows-x64-setup\.exe/);
  assert.match(workflow, /dist\\rust-player-windows-x86-setup\.exe/);
  assert.match(workflow, /name: windows-x64-installer/);
  assert.match(workflow, /name: windows-x86-installer/);
  assert.match(workflow, /^  windows-universal:/m);
  assert.match(workflow, /needs: \[windows, windows32\]/);
  assert.match(workflow, /choco install nsis/);
  assert.match(workflow, /^          name: rust-player-windows$/m);
  const universalNsis = fs.readFileSync(
    path.join(root, 'scripts/package-windows-universal.nsi'),
    'utf8'
  );
  assert.match(universalNsis, /PROCESSOR_ARCHITEW6432/);
  assert.match(universalNsis, /rust-player-windows-x64-setup\.exe/);
  assert.match(universalNsis, /rust-player-windows-x86-setup\.exe/);
  assert.match(universalNsis, /rust-player-windows-universal-setup\.exe/);
  assert.match(workflow, /needs: \[windows-universal, macos, linux-universal, android\]/);
  for (const intermediate of [
    'windows-x64-installer',
    'windows-x86-installer',
    'macos-engine-arm64',
    'macos-engine-x86_64',
    'linux-packages-x86_64',
    'linux-packages-aarch64',
    'ffmpeg-win32-static'
  ]) {
    assert.ok(
      workflow.includes(`release-files/${intermediate}`),
      `publish job must exclude intermediate artifact ${intermediate}`
    );
  }

  const windows32Script = fs.readFileSync(
    path.join(root, 'scripts/build-ffmpeg-windows32.sh'),
    'utf8'
  );
  assert.match(windows32Script, /--toolchain=msvc/);
  assert.match(windows32Script, /--arch=x86/);
  assert.match(windows32Script, /--enable-static/);
  assert.match(windows32Script, /--enable-schannel/);
  assert.match(windows32Script, /Missing 32-bit avcodec\.lib/);
  const engineCargo = fs.readFileSync(path.join(root, 'engine/Cargo.toml'), 'utf8');
  assert.match(engineCargo, /ffmpeg-static = \["ffmpeg", "ffmpeg-sys-next\/static"\]/);
});

test('macOS releases build one universal DMG and PKG for Apple Silicon and Intel', () => {
  assert.match(workflow, /^  macos-engine:/m);
  assert.match(workflow, /runner: macos-26-intel\s+arch: x86_64/);
  assert.match(workflow, /runner: macos-26\s+arch: arm64/);
  assert.match(workflow, /targets: aarch64-apple-darwin,x86_64-apple-darwin/);
  assert.match(workflow, /lipo -create -output src-tauri\/resources\/player\/rustplay/);
  assert.match(workflow, /--target universal-apple-darwin --bundles app,dmg/);
  assert.match(workflow, /lipo -archs/);
  assert.match(workflow, /pkgbuild --component/);
  assert.match(workflow, /rust-player-macos-universal\.dmg/);
  assert.match(workflow, /rust-player-macos-universal\.pkg/);
  assert.match(workflow, /^          name: rust-player-macos$/m);
  assert.match(workflow, /needs: macos-engine/);
  assert.doesNotMatch(workflow, /rust-player-macos-\$\{\{ matrix\.arch \}\}/);
});

test('Linux releases build one architecture-detecting universal installer', () => {
  const installer = fs.readFileSync(
    path.join(root, 'scripts/linux-universal-installer.sh'),
    'utf8'
  );
  assert.match(workflow, /runner: ubuntu-latest\s+arch: x86_64/);
  assert.match(workflow, /runner: ubuntu-24\.04-arm\s+arch: aarch64/);
  assert.match(installer, /uname -m/);
  assert.match(installer, /x86_64\|amd64/);
  assert.match(installer, /aarch64\|arm64/);
  assert.match(installer, /__PAYLOAD_LINE__/);
  assert.match(workflow, /^  linux-universal:/m);
  assert.match(workflow, /needs: linux/);
  assert.match(workflow, /rust-player-linux-universal\.run/);
  assert.match(workflow, /^          name: rust-player-linux$/m);
  assert.match(workflow, /^          name: linux-packages-\$\{\{ matrix\.arch \}\}$/m);
});

test('Android setup installs the Rust Player launcher icons before build', () => {
  const setupScript = fs.readFileSync(path.join(root, 'scripts/setup-android-player.sh'), 'utf8');
  const packageScript = fs.readFileSync(path.join(root, 'scripts/package-android-native-player.sh'), 'utf8');
  const iconRoot = path.join(root, 'src-tauri/icons/android');
  assert.match(packageScript, /bash "\$root\/scripts\/setup-android-player\.sh"/);
  assert.match(setupScript, /icons="\$root\/src-tauri\/icons\/android"/);
  assert.match(setupScript, /cp -R "\$icons\/\." "\$res\/"/);
  assert.match(setupScript, /android:roundIcon="@mipmap\/ic_launcher_round"/);
  for (const file of [
    'mipmap-anydpi-v26/ic_launcher.xml',
    'mipmap-hdpi/ic_launcher.png',
    'mipmap-mdpi/ic_launcher.png',
    'mipmap-xhdpi/ic_launcher.png',
    'mipmap-xxhdpi/ic_launcher.png',
    'mipmap-xxxhdpi/ic_launcher.png',
    'mipmap-xxxhdpi/ic_launcher_foreground.png',
    'mipmap-xxxhdpi/ic_launcher_round.png',
    'values/ic_launcher_background.xml'
  ]) {
    assert.ok(fs.existsSync(path.join(iconRoot, file)), `missing Android icon resource: ${file}`);
  }
  const background = fs.readFileSync(path.join(iconRoot, 'values/ic_launcher_background.xml'), 'utf8');
  assert.match(background, /#0A0A0A/i);
});

test('Android build pins NDK r30 matching the bundled libmpv libc++ ABI', () => {
  assert.match(workflow, /android-ndk-r30-linux\.zip/);
  assert.match(workflow, /5107f898313790e449e87eee2183d9a20602dee9/);
  assert.match(workflow, /mv "\$RUNNER_TEMP\/android-ndk-r30" "\$ANDROID_HOME\/ndk\/30\.0\.16248370"/);
  assert.match(workflow, /NDK_HOME="\$ANDROID_HOME\/ndk\/30\.0\.16248370"/);
  assert.doesNotMatch(workflow, /android-ndk-r27|27\.0\.12077973/);
});

test('Android native player never deletes android-activity global references as local refs', () => {
  const lib = fs.readFileSync(path.join(root, 'native-player/src/lib.rs'), 'utf8');
  assert.match(lib, /new_global_ref\(&activity\)/);
  assert.doesNotMatch(lib, /delete_local_ref\(activity\)/);
});

test('build caches are keyed by the pinned build scripts', () => {
  assert.match(workflow, /hashFiles\('scripts\/build-ffmpeg\.sh'\)/);
  assert.match(workflow, /hashFiles\('scripts\/package-android-native-player\.sh'\)/);
});

test('Android build reuses native, cargo-ndk, and Gradle caches', () => {
  assert.match(workflow, /Cache Android native player build/);
  assert.match(workflow, /path: \$\{\{ runner\.temp \}\}\/rust-player-mpv-prefix/);
  assert.match(workflow, /MPV_ANDROID_PREFIX_CACHE: \$\{\{ runner\.temp \}\}\/rust-player-mpv-prefix/);
  assert.match(workflow, /Cache cargo-ndk/);
  assert.match(workflow, /path: ~\/\.cargo\/bin\/cargo-ndk/);
  assert.match(workflow, /Cache Gradle dependencies/);
  assert.match(workflow, /~\/\.gradle\/caches/);
  assert.match(workflow, /hashFiles\('package-lock\.json', 'src-tauri\/tauri\.conf\.json'\)/);
});
