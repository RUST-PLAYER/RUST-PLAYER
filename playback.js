/* Live playback with HLS, MPEG-TS, HTTP-FLV, DASH, direct formats, custom headers, and automatic recovery. */
(function (root, factory) {
  const api = factory();
  if (typeof module === 'object' && module.exports) module.exports = api;
  else root.PulsePlayback = api;
})(typeof globalThis !== 'undefined' ? globalThis : this, function () {
  const hlsConfig = {
    enableWorker: true,
    lowLatencyMode: false,
    backBufferLength: 15,
    maxBufferLength: 24,
    maxMaxBufferLength: 48,
    liveSyncDurationCount: 3,
    maxLiveSyncPlaybackRate: 1,
    abrEwmaDefaultEstimate: 8000000,
    capLevelToPlayerSize: true,
    manifestLoadingMaxRetry: 2,
    levelLoadingMaxRetry: 2,
    fragLoadingMaxRetry: 3,
  };
  const tsConfig = {
    enableWorker: true,
    enableStashBuffer: true,
    stashInitialSize: 2 * 1024 * 1024,
    lazyLoad: false,
    liveBufferLatencyChasing: false,
    autoCleanupSourceBuffer: true,
    autoCleanupMaxBackwardDuration: 25,
    autoCleanupMinBackwardDuration: 12,
  };
  const validFormats = new Set(['hls', 'ts', 'flv', 'dash', 'direct']);

  function nextFormat(current) {
    if (current === 'hls') return 'ts';
    if (current === 'ts') return 'hls';
    if (current === 'flv') return 'hls';
    return current;
  }

  function create(video, urlFor, options = {}) {
    const Hls = options.Hls || globalThis.Hls;
    const tsLib = options.mpegts || globalThis.mpegts;
    const dashLib = options.dashjs || globalThis.dashjs;
    const status = options.onStatus || (() => {});
    const fixedFormat = Boolean(options.fixedFormat);
    const headers = options.headers && typeof options.headers === 'object' ? options.headers : null;
    const proxyUrl = typeof options.proxyUrl === 'function' ? options.proxyUrl : null;
    const onCodecFallback = typeof options.onCodecFallback === 'function' ? options.onCodecFallback : null;

    let format = validFormats.has(options.format) ? options.format : 'hls';
    let failures = 0;
    let generation = 0;
    let hls = null;
    let ts = null;
    let dash = null;
    let closed = false;
    let tearingDown = false;
    let mediaRecovered = false;
    let retryTimer = null;
    let stallTimer = null;
    let stableTimer = null;
    let audioTimer = null;
    let audioMissing = false;
    let lastTime = -1;

    function resolveUrl(fmt) {
      const raw = urlFor(fmt);
      return proxyUrl ? proxyUrl(raw, headers, fmt) : raw;
    }

    function clearTimers() {
      clearTimeout(retryTimer);
      clearTimeout(stallTimer);
      clearTimeout(stableTimer);
      clearTimeout(audioTimer);
      retryTimer = stallTimer = stableTimer = audioTimer = null;
    }

    function release() {
      tearingDown = true;
      generation++;
      if (hls) {
        const p = hls;
        hls = null;
        try { p.destroy(); } catch {}
      }
      if (ts) {
        const p = ts;
        ts = null;
        try { p.destroy(); } catch {}
      }
      if (dash) {
        const p = dash;
        dash = null;
        try { p.reset(); } catch {}
      }
      try {
        video.pause();
        video.removeAttribute('src');
        video.load();
      } catch {}
      tearingDown = false;
    }

    function armStall(ms) {
      clearTimeout(stallTimer);
      stallTimer = setTimeout(() => failure('Stream timed out'), ms);
    }

    function failure() {
      if (closed || tearingDown || retryTimer) return;
      clearTimers();
      release();
      failures++;
      const backoffMs = Math.min(8000, 1000 * 2 ** Math.max(0, failures - 1));
      if (failures >= 5) {
        failures = 0;
        const alt = fixedFormat ? format : nextFormat(format);
        if (alt !== format) {
          format = alt;
          status(`Switching to ${format.toUpperCase()}…`);
        } else {
          status('Reconnecting · 5/5');
        }
      } else {
        status(`Reconnecting · ${failures}/5`);
      }
      retryTimer = setTimeout(() => {
        retryTimer = null;
        start();
      }, backoffMs);
    }

    function start() {
      if (closed) return;
      clearTimers();
      release();
      lastTime = -1;
      mediaRecovered = false;
      audioMissing = false;
      const gen = generation;
      const isCurrent = () => !closed && !tearingDown && gen === generation;
      const rawUrl = urlFor(format);
      if (!rawUrl) {
        status('Invalid stream URL');
        return;
      }
      const streamUrl = resolveUrl(format);
      status(`Loading ${format.toUpperCase()}…`);
      armStall(20000);
      try {
        if (format === 'hls' && Hls?.isSupported()) {
          const cfg = { ...hlsConfig };
          if (headers) {
            cfg.xhrSetup = (xhr) => {
              for (const [k, v] of Object.entries(headers)) {
                if (v != null && v !== '') {
                  try { xhr.setRequestHeader(k, String(v)); } catch {}
                }
              }
            };
          }
          hls = new Hls(cfg);
          hls.on(Hls.Events.ERROR, (_, d) => {
            if (!isCurrent() || !d.fatal) return;
            if (Hls.ErrorTypes?.MEDIA_ERROR && d.type === Hls.ErrorTypes.MEDIA_ERROR) {
              if (!mediaRecovered && typeof hls?.recoverMediaError === 'function') {
                mediaRecovered = true;
                try { hls.recoverMediaError(); return; } catch {}
              }
              if (onCodecFallback && failures >= 2) {
                onCodecFallback(rawUrl, headers, format);
              }
            }
            failure();
          });
          hls.loadSource(streamUrl);
          hls.attachMedia(video);
        } else if (format === 'hls' && video.canPlayType('application/vnd.apple.mpegurl')) {
          video.src = streamUrl;
        } else if ((format === 'ts' || format === 'flv') && tsLib?.isSupported()) {
          const type = format === 'flv' ? 'flv' : 'mpegts';
          const mediaSource = { type, isLive: true, url: streamUrl };
          if (headers) mediaSource.headers = { ...headers };
          ts = tsLib.createPlayer(mediaSource, { ...tsConfig });
          if (tsLib.Events.MEDIA_INFO) {
            ts.on(tsLib.Events.MEDIA_INFO, (info) => {
              if (!isCurrent()) return;
              if (info && info.hasAudio === false) {
                audioMissing = true;
                status('No audio in WebView (AC3/EAC3) · try Open in mpv');
                if (onCodecFallback) onCodecFallback(rawUrl, headers, format);
              }
            });
          }
          ts.on(tsLib.Events.ERROR, () => {
            if (isCurrent()) failure();
          });
          ts.attachMediaElement(video);
          ts.load();
        } else if (format === 'dash' && dashLib?.MediaPlayer) {
          dash = dashLib.MediaPlayer().create();
          dash.on?.(dashLib.MediaPlayer.events?.ERROR || 'error', () => {
            if (isCurrent()) failure();
          });
          dash.initialize(video, streamUrl, true);
        } else if (format === 'dash' || format === 'direct') {
          video.src = streamUrl;
        } else {
          failure();
          return;
        }
        Promise.resolve(video.play()).catch((e) => {
          if (!isCurrent()) return;
          if (e?.name === 'NotAllowedError') {
            clearTimeout(stallTimer);
            status('Playback needs permission to start.');
          } else if (e?.name === 'NotSupportedError') {
            if (onCodecFallback) onCodecFallback(rawUrl, headers, format);
            failure();
          }
        });
      } catch {
        failure();
      }
    }

    function onPlaying() {
      if (closed || tearingDown) return;
      clearTimeout(stallTimer);
      if (!audioMissing) status(`Live · ${format.toUpperCase()}`);
      clearTimeout(stableTimer);
      stableTimer = setTimeout(() => { failures = 0; }, 30000);
      clearTimeout(audioTimer);
      if (!video.muted && onCodecFallback) {
        const gen = generation;
        audioTimer = setTimeout(() => {
          if (closed || tearingDown || gen !== generation || video.paused || video.muted) return;
          const decoded = video.webkitAudioDecodedByteCount;
          if (typeof decoded === 'number' && decoded === 0 && video.currentTime > 2) {
            audioMissing = true;
            status('No audio in WebView (AC3/EAC3) · opening native viewer…');
            onCodecFallback(urlFor(format), headers, format);
          }
        }, 4000);
      }
    }

    function onTimeUpdate() {
      if (closed || tearingDown || video.paused) return;
      if (video.currentTime !== lastTime) {
        lastTime = video.currentTime;
        armStall(15000);
      }
    }

    function onWaiting() {
      if (closed || tearingDown) return;
      clearTimeout(stableTimer);
      status('Buffering…');
      armStall(15000);
    }

    function onError() {
      if (!closed && !tearingDown) failure();
    }

    video.addEventListener('playing', onPlaying);
    video.addEventListener('timeupdate', onTimeUpdate);
    video.addEventListener('waiting', onWaiting);
    video.addEventListener('error', onError);
    video.addEventListener('ended', onError);

    return {
      start,
      retry: start,
      destroy() {
        if (closed) return;
        closed = true;
        clearTimers();
        video.removeEventListener('playing', onPlaying);
        video.removeEventListener('timeupdate', onTimeUpdate);
        video.removeEventListener('waiting', onWaiting);
        video.removeEventListener('error', onError);
        video.removeEventListener('ended', onError);
        release();
      },
    };
  }

  return { create };
});
