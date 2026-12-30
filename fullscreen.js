/* Shared expanded fullscreen player controls for Windows, macOS, Linux, Android and Fire TV. */
(() => {
  const side = document.querySelector('#side');
  const video = document.querySelector('#v');
  const button = document.querySelector('#tv-fullscreen');
  if (!side || !video || !button) return;

  const isTv = document.documentElement.classList.contains('tv') ||
    /AFT[A-Z0-9]+|Android TV|GoogleTV|Fire TV|SmartTV|PulseTV/i.test(navigator.userAgent);
  if (isTv) button.hidden = false;

  let hideTimer = null;

  // --- Native mpv overlay (shown over the embedded HWND on Windows) ---
  let overlay = null;
  let paused = false;

  function buildOverlay() {
    if (overlay) return;
    overlay = document.createElement('div');
    overlay.id = 'mpv-overlay';
    overlay.setAttribute('aria-label', 'Player controls');
    overlay.style.cssText = [
      'position:absolute',
      'inset:auto 0 0 0',
      'z-index:2000',
      'display:flex',
      'align-items:center',
      'justify-content:center',
      'gap:12px',
      'padding:14px 20px',
      'background:linear-gradient(transparent,rgba(0,0,0,.72))',
      'opacity:0',
      'pointer-events:none',
      'transition:opacity .25s cubic-bezier(.16,1,.3,1)',
    ].join(';');

    function btn(label, onclick) {
      const b = document.createElement('button');
      b.type = 'button';
      b.textContent = label;
      b.style.cssText = [
        'background:rgba(255,255,255,.12)',
        'color:#ededed',
        'border:1px solid rgba(255,255,255,.18)',
        'border-radius:6px',
        'padding:7px 16px',
        'font-size:13px',
        'cursor:pointer',
        'backdrop-filter:blur(4px)',
      ].join(';');
      b.addEventListener('mouseenter', () => { b.style.background = 'rgba(255,255,255,.22)'; });
      b.addEventListener('mouseleave', () => { b.style.background = 'rgba(255,255,255,.12)'; });
      b.addEventListener('click', onclick);
      return b;
    }

    function mpvCmd(command) {
      const inv = window.__TAURI__?.core?.invoke || window.__TAURI__?.invoke;
      if (inv) inv('native_player_command', { slot: 'main', command }).catch(() => {});
    }

    const seekBack = btn('⏮ 10s', () => mpvCmd(['seek', -10, 'relative']));
    const playPause = btn('⏸ Pause', () => {
      paused = !paused;
      playPause.textContent = paused ? '▶ Play' : '⏸ Pause';
      mpvCmd(['set_property', 'pause', paused]);
    });
    const seekFwd = btn('10s ⏭', () => mpvCmd(['seek', 10, 'relative']));
    const exitBtn = btn('✕ Exit fullscreen', () => exitExpanded());

    exitBtn.style.marginLeft = 'auto';

    overlay.appendChild(seekBack);
    overlay.appendChild(playPause);
    overlay.appendChild(seekFwd);
    overlay.appendChild(exitBtn);
    side.appendChild(overlay);
  }

  function showOverlay() {
    if (!overlay) return;
    overlay.style.opacity = '1';
    overlay.style.pointerEvents = 'auto';
  }

  function hideOverlay() {
    if (!overlay) return;
    overlay.style.opacity = '0';
    overlay.style.pointerEvents = 'none';
  }
  // --- end overlay ---

  function isExpanded() {
    return side.classList.contains('pulse-expanded');
  }

  function clearHideTimer() {
    if (hideTimer != null) {
      clearTimeout(hideTimer);
      hideTimer = null;
    }
  }

  function showControls() {
    if (!isExpanded()) return;
    side.classList.add('controls-visible');
    showOverlay();
    clearHideTimer();
    hideTimer = setTimeout(() => {
      if (isExpanded()) {
        side.classList.remove('controls-visible');
        hideOverlay();
      }
    }, 5000);
  }

  function setNativeFullscreen(on) {
    const inv = globalThis.__TAURI__?.core?.invoke;
    if (inv) inv('set_native_player_fullscreen', { slot: 'main', fullscreen: Boolean(on) }).catch(() => {});
  }

  function enterExpanded() {
    if (isExpanded()) return;
    setNativeFullscreen(true);
    button.hidden = false;
    side.classList.add('pulse-expanded', 'controls-visible');
    button.textContent = 'Exit full screen';
    button.setAttribute('aria-pressed', 'true');
    button.focus({ preventScroll: true });
    buildOverlay();
    paused = false;
    if (overlay.children[1]) overlay.children[1].textContent = '⏸ Pause';
    showControls();
  }

  function exitExpanded() {
    if (!isExpanded()) return false;
    setNativeFullscreen(false);
    clearHideTimer();
    side.classList.remove('pulse-expanded', 'controls-visible');
    hideOverlay();
    button.textContent = 'Full screen';
    button.setAttribute('aria-pressed', 'false');
    if (!isTv) button.hidden = true;
    if (isTv && typeof window.PulseFocusChannelList === 'function') window.PulseFocusChannelList();
    else button.focus({ preventScroll: true });
    return true;
  }

  button.setAttribute('aria-pressed', 'false');
  button.addEventListener('click', () => {
    if (isExpanded()) exitExpanded();
    else enterExpanded();
  });

  // Listen above the player element too: the embedded mpv child surface can
  // intercept pointer movement before it reaches #side.
  function showControlsFromPointer(e) {
    // Pressing Exit must not re-show the overlay under the cursor before
    // mouseup, which would steal the click from the button.
    if (e.target && e.target.closest && e.target.closest('#tv-fullscreen')) return;
    showControls();
  }
  window.addEventListener('pointermove', showControlsFromPointer, { capture: true, passive: true });
  window.addEventListener('mousemove', showControlsFromPointer, { capture: true, passive: true });
  window.addEventListener('pointerdown', showControlsFromPointer, { capture: true, passive: true });
  // Touch fallbacks for Android WebViews that do not emit pointer events.
  window.addEventListener('touchstart', showControlsFromPointer, { capture: true, passive: true });
  window.addEventListener('touchmove', showControlsFromPointer, { capture: true, passive: true });
  side.addEventListener('mousemove', showControlsFromPointer);
  side.addEventListener('pointerdown', showControlsFromPointer);
  side.addEventListener('click', e => {
    if (isExpanded() && e.target === video) showControls();
  });

  document.addEventListener('keydown', e => {
    if (!isExpanded()) return;
    if (e.key === 'Escape') {
      exitExpanded();
      e.preventDefault();
      e.stopPropagation();
      return;
    }
    // Android TV / Fire TV remote back key
    if (e.key === 'GoBack' || e.key === 'Back') {
      if (exitExpanded()) e.preventDefault();
      return;
    }
    showControls();
  });

  // Relay cursor movement emitted by the Rust backend when the native mpv
  // HWND surface intercepts pointer events on Windows.
  if (window.__TAURI__?.event) {
    window.__TAURI__.event.listen('native-player-pointer-move', showControls);
  }

  // Exit expanded mode automatically when navigating away from the Browse screen.
  const appScreen = document.querySelector('#app');
  if (appScreen) {
    new MutationObserver(() => {
      if (appScreen.classList.contains('hide') && isExpanded()) exitExpanded();
    }).observe(appScreen, { attributes: true, attributeFilter: ['class'] });
  }

  window.PulseEnterExpanded = enterExpanded;
  window.PulseExitExpanded = exitExpanded;
})();
