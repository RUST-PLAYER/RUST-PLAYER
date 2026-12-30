/* M3U/M3U8 parsing, Stalker Portal helpers, and live stream format detection. */
(function (root, factory) {
  const api = factory();
  if (typeof module === 'object' && module.exports) module.exports = api;
  else root.PulseFormats = api;
})(typeof globalThis !== 'undefined' ? globalThis : this, function () {
  const MAC_RE = /^([0-9A-Fa-f]{2}:){5}[0-9A-Fa-f]{2}$/;

  function normalizeMac(value) {
    const clean = String(value || '').trim().toUpperCase().replace(/-/g, ':');
    const hex = clean.replace(/[^0-9A-F]/g, '');
    if (hex.length === 12) {
      return hex.match(/.{2}/g).join(':');
    }
    return clean;
  }

  function validateMac(value) {
    const mac = normalizeMac(value);
    if (!MAC_RE.test(mac)) {
      throw new Error('Enter a valid MAC address (e.g. 00:1A:79:XX:XX:XX).');
    }
    return mac;
  }

  function normalizePortalUrl(value) {
    const raw = String(value || '').trim();
    if (!raw) throw new Error('Enter the portal URL.');
    let u;
    try { u = new URL(raw); } catch { throw new Error('Enter a valid HTTP or HTTPS portal URL.'); }
    if (!['http:', 'https:'].includes(u.protocol)) {
      throw new Error('Portal URL must start with http:// or https://.');
    }
    if (u.username || u.password) {
      throw new Error('Do not put login details inside the portal URL.');
    }
    return u.toString().replace(/\/+$/, '');
  }

  function detectStreamFormat(url, fallback = 'hls') {
    const s = String(url || '').trim().toLowerCase();
    if (s.startsWith('rtsp://') || s.startsWith('rtsps://')) return 'rtsp';
    const path = s.split(/[?#]/)[0];
    if (path.endsWith('.m3u8') || path.includes('/hls/')) return 'hls';
    if (path.endsWith('.ts')) return 'ts';
    if (path.endsWith('.flv')) return 'flv';
    if (path.endsWith('.mpd')) return 'dash';
    if (path.endsWith('.mp4') || path.endsWith('.mkv') || path.endsWith('.webm') || path.endsWith('.mov')) return 'direct';
    return fallback;
  }

  function parsedUrl(raw) {
    const input = String(raw || '').trim();
    if (!input) return null;
    const normalized = /^[a-z][a-z\d+.-]*:\/\//i.test(input) ? input : 'http://' + input;
    try { return new URL(normalized); } catch { return null; }
  }

  function hostOf(raw) {
    const u = parsedUrl(raw);
    return u ? u.hostname.replace(/^\[|\]$/g, '').toLowerCase() : '';
  }

  // Mirrors the native URL policy so the UI can ask for explicit consent before
  // connecting to non-public addresses or using unencrypted HTTP.
  function isLocalAddress(raw) {
    const host = hostOf(raw);
    if (!host) return false;
    if (host === 'localhost' || host.endsWith('.localhost') || host === 'local' ||
      host.endsWith('.local') || host.endsWith('.internal') || host.endsWith('.home.arpa')) return true;
    if (host.includes(':')) {
      if (host === '::1' || host === '::') return true;
      if (host.startsWith('::ffff:')) {
        const mapped = host.slice(7);
        if (/^\d+\.\d+\.\d+\.\d+$/.test(mapped)) return isLocalAddress('http://' + mapped);
        const groups = mapped.split(':');
        if (groups.length === 2 && groups.every(group => /^[0-9a-f]{1,4}$/.test(group))) {
          const high = parseInt(groups[0], 16), low = parseInt(groups[1], 16);
          const octets = [high >> 8, high & 255, low >> 8, low & 255];
          return isLocalAddress('http://' + octets.join('.'));
        }
        // Unrecognised mapped-IPv6 forms are treated as local to fail closed.
        return true;
      }
      const [left, right] = host.split('::');
      const leftGroups = left ? left.split(':') : [];
      const rightGroups = right ? right.split(':') : [];
      const groups = right === undefined
        ? leftGroups
        : [...leftGroups, ...Array(Math.max(8 - leftGroups.length - rightGroups.length, 0)).fill('0'), ...rightGroups];
      const seg = groups.map(group => parseInt(group || '0', 16) || 0);
      const first = seg[0] || 0, second = seg[1] || 0;
      // Only global unicast (2000::/3) is public. Exclude the IANA
      // special-purpose blocks inside it, matching the Rust policy.
      if ((first & 0xe000) !== 0x2000) return true;
      if (first === 0x2001 && (second & 0xfe00) === 0) return true; // 2001::/23 IETF protocol assignments
      if (first === 0x2001 && second === 0x0db8) return true; // 2001:db8::/32 documentation
      if (first === 0x2002) return true; // 2002::/16 6to4
      if (first === 0x3fff && (second & 0xf000) === 0) return true; // 3fff::/20 documentation
      return false;
    }
    const parts = host.match(/^(\d{1,3})\.(\d{1,3})\.(\d{1,3})\.(\d{1,3})$/);
    if (!parts) return false;
    const [a, b, c] = parts.slice(1).map(Number);
    if (a === 0 || a === 10 || a === 127 || a >= 224) return true;
    if (a === 100 && b >= 64 && b <= 127) return true;
    if (a === 169 && b === 254) return true;
    if (a === 172 && b >= 16 && b <= 31) return true;
    if (a === 192 && b === 168) return true;
    if (a === 192 && b === 0 && (c === 0 || c === 2)) return true;
    if (a === 198 && (b === 18 || b === 19)) return true;
    if (a === 198 && b === 51 && c === 100) return true; // documentation
    if (a === 203 && b === 0 && c === 113) return true; // documentation
    return false;
  }

  function isIpLiteral(raw) {
    const u = parsedUrl(raw);
    if (!u) return false;
    const host = u.hostname.replace(/^\[|\]$/g, '');
    if (!host) return false;
    if (host.includes(':')) return true; // WHATWG URL only parses bracketed IPv6 literals
    const parts = host.split('.');
    return parts.length === 4 && parts.every(part => /^\d{1,3}$/.test(part) && Number(part) <= 255);
  }

  function usesInsecureHttp(raw) {
    const input = String(raw || '').trim();
    if (!input) return false;
    if (!input.includes('://')) return true; // Xtream server fields default to http://
    const u = parsedUrl(input);
    return u?.protocol === 'http:';
  }

  function mediaPolicyError(raw, account) {
    const input = String(raw || '').trim();
    if (!input) return 'This entry has no playable URL.';
    let u;
    try { u = new URL(input); } catch { return 'Enter a valid stream URL.'; }
    if (!['http:', 'https:', 'rtsp:', 'rtsps:'].includes(u.protocol)) {
      return 'Only HTTP, HTTPS, RTSP, and RTSPS streams are supported.';
    }
    if ((u.protocol === 'rtsp:' || u.protocol === 'rtsps:') && account?.allowLocal !== true) {
      return 'RTSP streams require local/private network access consent because the player cannot restrict their connection destinations. Edit the playlist and enable local/private network access to continue.';
    }
    if (isLocalAddress(input) && account?.allowLocal !== true) {
      return 'This stream uses a local/private network address. Edit the playlist and enable local network access to continue.';
    }
    if (u.protocol === 'http:' && account?.allowHttp !== true) {
      return 'This stream uses unencrypted HTTP. Edit the playlist and confirm the HTTP warning to continue.';
    }
    return '';
  }

  function attr(line, name) {
    const re = new RegExp(name + '="([^"]*)"', 'i');
    const m = line.match(re);
    return m ? m[1].trim() : '';
  }

  function parseM3U(text) {
    const lines = String(text || '').replace(/\r\n?/g, '\n').split('\n');
    let guideUrl = '';
    const liveCats = new Map(), vodCats = new Map(), seriesCats = new Map();
    const live = [], vod = [], series = [];
    let current = null;

    const addCat = (map, name) => {
      const label = (name || 'Uncategorized').trim() || 'Uncategorized';
      if (!map.has(label)) map.set(label, { category_id: String(map.size + 1), category_name: label });
      return map.get(label).category_id;
    };

    for (let i = 0; i < lines.length; i++) {
      const line = lines[i].trim();
      if (!line) continue;
      if (line.startsWith('#EXTM3U')) {
        guideUrl = attr(line, 'x-tvg-url') || attr(line, 'url-tvg') || guideUrl;
        continue;
      }
      if (line.startsWith('#EXTINF')) {
        const comma = line.lastIndexOf(',');
        const title = comma >= 0 ? line.slice(comma + 1).trim() : '';
        current = {
          name: title || attr(line, 'tvg-name') || 'Untitled',
          epg_channel_id: attr(line, 'tvg-id'),
          stream_icon: attr(line, 'tvg-logo'),
          group: attr(line, 'group-title') || 'Uncategorized'
        };
        continue;
      }
      if (line.startsWith('#')) continue;
      if (!/^https?:\/\//i.test(line) && !/^rtsps?:\/\//i.test(line)) {
        current = null;
        continue;
      }

      const meta = current || { name: line.split('/').pop()?.split('?')[0] || 'Channel', epg_channel_id: '', stream_icon: '', group: 'Uncategorized' };
      current = null;
      const lower = line.toLowerCase();
      const groupLower = meta.group.toLowerCase();
      const isSeries = /\/series\//i.test(lower) || /\bs\d{1,2}\s?e\d{1,2}\b/i.test(meta.name);
      const isMovie = !isSeries && (/\/movie\//i.test(lower) || /\.(mp4|mkv|avi|mov|webm)(\?|$)/i.test(lower) || /\b(movie|vod|film)\b/i.test(groupLower));

      if (isSeries) {
        const catId = addCat(seriesCats, meta.group);
        series.push({
          series_id: String(series.length + 1),
          name: meta.name,
          cover: meta.stream_icon,
          category_id: catId,
          direct_url: line
        });
      } else if (isMovie) {
        const catId = addCat(vodCats, meta.group);
        const extMatch = lower.split(/[?#]/)[0].match(/\.([a-z0-9]{2,4})$/);
        vod.push({
          stream_id: String(vod.length + 1),
          name: meta.name,
          stream_icon: meta.stream_icon,
          category_id: catId,
          container_extension: extMatch ? extMatch[1] : 'mp4',
          direct_url: line
        });
      } else {
        const catId = addCat(liveCats, meta.group);
        live.push({
          stream_id: String(live.length + 1),
          name: meta.name,
          stream_icon: meta.stream_icon,
          epg_channel_id: meta.epg_channel_id,
          category_id: catId,
          direct_url: line
        });
      }
    }

    return {
      guideUrl,
      live: { cats: [...liveCats.values()], list: live },
      vod: { cats: [...vodCats.values()], list: vod },
      series: { cats: [...seriesCats.values()], list: series }
    };
  }

  return { normalizeMac, validateMac, normalizePortalUrl, detectStreamFormat, parseM3U, isLocalAddress, isIpLiteral, usesInsecureHttp, mediaPolicyError };
});
