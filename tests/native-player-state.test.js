const test = require('node:test');
const assert = require('node:assert/strict');
const state = require('../native-player-state.js');

test('recognizes desktop engine and Android mpv launch modes without claiming playback', () => {
  const embedded = state.launch({mode: 'engine-embedded', slot: 'main'});
  assert.equal(embedded.recognized, true);
  assert.equal(embedded.embedded, true);
  assert.equal(embedded.waitForStatus, false);
  assert.equal(embedded.controls, true);
  assert.equal(embedded.initialStatus, 'Native player launched');
  assert.doesNotMatch(embedded.initialStatus, /Playing/);

  const windowed = state.launch('engine-window');
  assert.equal(windowed.recognized, true);
  assert.equal(windowed.embedded, false);
  assert.equal(windowed.controls, false);

  const android = state.launch({mode: 'mpv-embedded', session: 'session-1', slot: 'main'});
  assert.equal(android.recognized, true);
  assert.equal(android.waitForStatus, true);
  assert.equal(android.session, 'session-1');
  assert.equal(android.initialStatus, 'Starting native player…');
});

test('unknown modes are rejected instead of reported as playing', () => {
  const launch = state.launch({mode: 'mystery-mode'});
  assert.equal(launch.recognized, false);
  assert.equal(launch.initialStatus, '');
});

test('status transitions cover starting, loading, playing, error, and closed', () => {
  assert.equal(state.statusUpdate('starting').text, 'Starting native player…');
  assert.equal(state.statusUpdate('loading').text, 'Connecting to native player…');
  assert.equal(state.statusUpdate('playing').text, 'Playing · native mpv');

  const error = state.statusUpdate('error', 'Playback error: connection refused');
  assert.equal(error.kind, 'error');
  assert.equal(error.text, 'Playback error: connection refused');
  assert.equal(error.terminal, true);
  assert.equal(error.clear, false);

  const closed = state.statusUpdate('closed');
  assert.equal(closed.kind, 'closed');
  assert.equal(closed.clear, true);
});

test('stale session or slot events are ignored after a restart', () => {
  const entry = {session: 'new-session', slot: 'main'};
  assert.equal(state.shouldAcceptStatus(entry, {session: 'new-session', slot: 'main'}), true);
  assert.equal(state.shouldAcceptStatus(entry, {session: 'old-session', slot: 'main'}), false);
  assert.equal(state.shouldAcceptStatus(entry, {session: 'new-session', slot: '1'}), false);
  assert.equal(state.shouldAcceptStatus(null, {session: 'new-session', slot: 'main'}), false);
});
