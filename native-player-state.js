/* Native player launch/status contract shared by desktop and Android. */
(function (root, factory) {
  const api = factory();
  if (typeof module === 'object' && module.exports) module.exports = api;
  else root.PulseNativePlayerState = api;
})(typeof globalThis !== 'undefined' ? globalThis : this, function () {
  const MODES = {
    'engine-embedded': {
      mode: 'engine-embedded',
      embedded: true,
      waitForStatus: false,
      controls: true,
      initialStatus: 'Native player launched'
    },
    'engine-window': {
      mode: 'engine-window',
      embedded: false,
      waitForStatus: false,
      controls: false,
      initialStatus: 'Native player window opened'
    },
    'mpv-embedded': {
      mode: 'mpv-embedded',
      embedded: true,
      waitForStatus: true,
      controls: true,
      initialStatus: 'Starting native player…'
    },
    'mpv-window': {
      mode: 'mpv-window',
      embedded: false,
      waitForStatus: false,
      controls: false,
      initialStatus: 'Native player window opened'
    }
  };

  function launch(result) {
    const value = result && typeof result === 'object' ? result : { mode: result };
    const mode = String(value.mode || '');
    const session = value.session ? String(value.session) : null;
    const slot = value.slot ? String(value.slot) : null;
    const definition = Object.prototype.hasOwnProperty.call(MODES, mode) ? MODES[mode] : null;
    if (!definition) {
      return {
        recognized: false,
        mode,
        session,
        slot,
        embedded: false,
        waitForStatus: false,
        controls: false,
        initialStatus: ''
      };
    }
    return Object.assign({}, definition, {
      recognized: true,
      session,
      slot,
      initialStatus: definition.initialStatus
    });
  }

  function statusUpdate(status, detail) {
    const value = String(status || '').toLowerCase();
    const message = String(detail || '').trim();
    switch (value) {
      case 'starting':
        return { kind: 'starting', text: 'Starting native player…', terminal: false, clear: false };
      case 'loading':
        return { kind: 'loading', text: 'Connecting to native player…', terminal: false, clear: false };
      case 'playing':
      case 'ready':
      case 'loaded':
        return { kind: 'playing', text: 'Playing · native mpv', terminal: false, clear: false };
      case 'error':
        return {
          kind: 'error',
          text: message || 'Native playback failed.',
          terminal: true,
          clear: false
        };
      case 'closed':
      case 'stopped':
        return { kind: 'closed', text: 'Native player closed', terminal: true, clear: true };
      default:
        return { kind: 'unknown', text: '', terminal: false, clear: false };
    }
  }

  function shouldAcceptStatus(entry, event) {
    if (!entry) return false;
    const session = event && event.session ? String(event.session) : '';
    const slot = event && event.slot ? String(event.slot) : '';
    if (session && entry.session && session !== String(entry.session)) return false;
    if (slot && entry.slot && slot !== String(entry.slot)) return false;
    return true;
  }

  return { MODES, launch, statusUpdate, shouldAcceptStatus };
});
