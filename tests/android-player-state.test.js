const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');

const root = path.join(__dirname, '..');
const pluginSource = path.join(root, 'src-tauri/android/MpvPlugin.kt');
const pluginGenerated = path.join(
  root,
  'src-tauri/gen/android/app/src/main/java/com/pulse/rustplayer/MpvPlugin.kt'
);
const activitySource = path.join(root, 'src-tauri/android/MpvNativeActivity.kt');
const activityGenerated = path.join(
  root,
  'src-tauri/gen/android/app/src/main/java/com/pulse/rustplayer/MpvNativeActivity.kt'
);
const mainActivity = path.join(
  root,
  'src-tauri/gen/android/app/src/main/java/com/pulse/rustplayer/MainActivity.kt'
);

const plugin = fs.readFileSync(pluginSource, 'utf8');
const lines = plugin.split(/\r?\n/);

function blockAfter(marker) {
  const start = plugin.indexOf(marker);
  assert.ok(start >= 0, `marker not found: ${marker}`);
  let depth = 0;
  let started = false;
  for (let index = start; index < plugin.length; index += 1) {
    if (plugin[index] === '{') {
      depth += 1;
      started = true;
    } else if (plugin[index] === '}') {
      depth -= 1;
      if (started && depth === 0) return plugin.slice(start, index + 1);
    }
  }
  assert.fail(`unbalanced block for marker: ${marker}`);
}

test('Android plugin source and generated copies stay identical', () => {
  assert.ok(fs.existsSync(pluginGenerated), 'generated MpvPlugin.kt is missing');
  assert.ok(fs.existsSync(activityGenerated), 'generated MpvNativeActivity.kt is missing');
  assert.equal(
    fs.readFileSync(pluginGenerated, 'utf8'),
    plugin,
    'run scripts/setup-android-player.sh to sync MpvPlugin.kt'
  );
  assert.equal(
    fs.readFileSync(activityGenerated, 'utf8'),
    fs.readFileSync(activitySource, 'utf8'),
    'run scripts/setup-android-player.sh to sync MpvNativeActivity.kt'
  );
});

test('every terminal session clear also clears playerActive', () => {
  const clears = [];
  lines.forEach((line, index) => {
    if (/activeSession = null/.test(line)) clears.push(index);
  });
  assert.ok(clears.length >= 2, 'expected terminal session clears in the plugin');
  for (const index of clears) {
    const window = lines.slice(index, index + 5).join('\n');
    assert.match(
      window,
      /playerActive = false/,
      `activeSession cleared without resetting playerActive at line ${index + 1}`
    );
  }
});

test('launchPending failure clears the session and playerActive through endActiveSession', () => {
  const launch = blockAfter('private fun launchPending()');
  assert.match(launch, /catch \(error: Exception\)/);
  assert.match(launch, /endActiveSession\(\s*session,\s*"error",/);
  assert.doesNotMatch(launch, /activeSession = null/);

  const end = blockAfter('private fun endActiveSession(');
  assert.match(end, /activeSession = null/);
  assert.match(end, /playerActive = false/);
  assert.match(end, /lastStatus = status/);
  assert.match(end, /nativeStatus\(session, slot, status, detail\)/);
});

test('onResume status timeout clears the session and playerActive', () => {
  const resume = blockAfter('override fun onResume(activity: AppCompatActivity)');
  assert.match(resume, /lastReplyAt < pingAt/);
  assert.match(resume, /endActiveSession\(session, "closed", "Native player closed"\)/);
  assert.doesNotMatch(resume, /activeSession = null/);
});

test('error status clears playerActive and stops the native window', () => {
  const receiver = blockAfter('private val statusReceiver = object : BroadcastReceiver()');
  assert.match(receiver, /endActiveSession\(session, status, detail, requestStop = true\)/);
  const end = blockAfter('private fun endActiveSession(');
  assert.match(end, /Intent\(MpvNativeActivity\.ACTION_STOP\)/);
});

test('MainActivity Back is only suppressed while playerActive is true', () => {
  const source = fs.readFileSync(mainActivity, 'utf8');
  assert.match(source, /if \(MpvPlugin\.playerActive\) return\s*\n\s*super\.onBackPressed\(\)/);
});
