const test = require('node:test');
const assert = require('node:assert/strict');
const { normalizeMac, validateMac, normalizePortalUrl, detectStreamFormat, parseM3U, isLocalAddress, isIpLiteral, usesInsecureHttp, mediaPolicyError } = require('../playlist-formats');

test('normalizes and validates Stalker MAC addresses', () => {
  assert.equal(normalizeMac('001a79aabbcc'), '00:1A:79:AA:BB:CC');
  assert.equal(validateMac('00-1a-79-11-22-33'), '00:1A:79:11:22:33');
  assert.throws(() => validateMac('not-a-mac'));
});

test('validates Stalker portal URLs and rejects embedded credentials', () => {
  assert.equal(normalizePortalUrl('http://example.com/c///'), 'http://example.com/c');
  assert.throws(() => normalizePortalUrl('ftp://example.com/c'));
  assert.throws(() => normalizePortalUrl('http://user:pass@example.com/c'));
});

test('detects live stream formats from URLs', () => {
  assert.equal(detectStreamFormat('http://example.com/live/1.m3u8'), 'hls');
  assert.equal(detectStreamFormat('http://example.com/live/1.ts?token=abc'), 'ts');
  assert.equal(detectStreamFormat('http://example.com/live/1.flv'), 'flv');
  assert.equal(detectStreamFormat('http://example.com/live/1.mpd'), 'dash');
  assert.equal(detectStreamFormat('http://example.com/movie/1.mp4'), 'direct');
  assert.equal(detectStreamFormat('rtsp://example.com/live/1'), 'rtsp');
  assert.equal(detectStreamFormat('http://example.com/live/123', 'ts'), 'ts');
});

test('parses M3U playlists into live, movies, series and XMLTV guide URL', () => {
  const sample = [
    '#EXTM3U x-tvg-url="https://example.com/epg.xml"',
    '#EXTINF:-1 tvg-id="bbc1.uk" tvg-logo="http://img/bbc.png" group-title="UK",BBC One HD',
    'http://example.com/live/bbc1.m3u8',
    '#EXTINF:-1 group-title="Movies",Test Movie',
    'http://example.com/movie/test.mp4',
    '#EXTINF:-1 group-title="Shows",My Show S01E02',
    'http://example.com/series/show_s01e02.mkv',
    '#EXTINF:-1 group-title="Bad",No Scheme',
    'ftp://bad.example.com/stream'
  ].join('\n');

  const parsed = parseM3U(sample);
  assert.equal(parsed.guideUrl, 'https://example.com/epg.xml');
  assert.equal(parsed.live.list.length, 1);
  assert.equal(parsed.live.list[0].epg_channel_id, 'bbc1.uk');
  assert.equal(parsed.live.list[0].stream_icon, 'http://img/bbc.png');
  assert.equal(parsed.vod.list.length, 1);
  assert.equal(parsed.vod.list[0].container_extension, 'mp4');
  assert.equal(parsed.series.list.length, 1);
  assert.equal(parsed.series.list[0].name, 'My Show S01E02');
});

test('detects local/private network addresses and insecure HTTP URLs', () => {
  for (const url of [
    'http://localhost:8080/player_api.php',
    'http://127.0.0.1:8080',
    'http://10.0.0.5/live/1.m3u8',
    'http://172.16.4.2:8080',
    'http://192.168.1.20',
    'http://169.254.1.2',
    'http://100.64.0.10',
    'http://[::1]:8080',
    'http://[fd00::1]',
    'http://[fe80::1]',
    'http://[ff02::1]',
    'http://[2001:db8::1]',
    'http://[2001:2::1]/',
    'http://[3fff::1]/',
    'http://[2001::1]/',
    'http://[2001:20::1]/',
    'http://[2002::1]/',
    'http://[5f00::1]/',
    'http://[64:ff9b::1]/',
    'http://[4000::1]/',
    'http://[100::1]',
    'http://198.51.100.1/',
    'http://203.0.113.1/',
    'http://192.0.2.1/',
    'http://240.0.0.1/',
    'http://router.local/guide.xml',
    'http://[::ffff:7f00:1]/',
    'http://[::ffff:127.0.0.1]/',
    'http://[::ffff:a00:1]/',
    'http://[::ffff:c0a8:101]/',
    'http://[::ffff:c633:6401]/',
    'http://[::ffff:cb00:7101]/',
    'http://2130706433/',
    'http://127.1/',
    'http://0x7f000001/'
  ]) {
    assert.equal(isLocalAddress(url), true, url);
  }
  for (const url of [
    'https://example.com/live/1.m3u8',
    'http://8.8.8.8/guide.xml',
    'https://[2001:4860:4860::8888]/',
    'https://[2606:4700:4700::1111]/',
    'http://[::ffff:808:808]/',
    'http://[::ffff:5db8:d822]/'
  ]) {
    assert.equal(isLocalAddress(url), false, url);
  }
  assert.equal(usesInsecureHttp('http://example.com'), true);
  assert.equal(usesInsecureHttp('example.com:8080'), true);
  assert.equal(usesInsecureHttp('https://example.com'), false);
  assert.equal(usesInsecureHttp('local://12345'), false);
});

test('recognizes only IP-literal destinations for connection-safe browser fallback', () => {
  for (const url of [
    'https://8.8.8.8/logo.png',
    'http://127.0.0.1/logo.png',
    'https://[2001:4860:4860::8888]/logo.png',
    'http://[::1]/logo.png',
    'http://2130706433/',
    'http://127.1/',
    'http://0x7f000001/'
  ]) {
    assert.equal(isIpLiteral(url), true, url);
  }
  for (const url of [
    'https://example.com/logo.png',
    'http://localhost/logo.png',
    'https://router.local/logo.png',
    'https://8.8.8.8.example.com/logo.png',
    'local://12345',
    ''
  ]) {
    assert.equal(isIpLiteral(url), false, url);
  }
});

test('media URL policy requires explicit local-network and HTTP consent', () => {
  const strict = { allowLocal: false, allowHttp: false };
  const allConsent = { allowLocal: true, allowHttp: true };

  assert.equal(mediaPolicyError('https://8.8.8.8/live/1.m3u8', strict), '');
  assert.equal(mediaPolicyError('https://8.8.8.8/live/1.m3u8', { allowLocal: true }), '');
  assert.match(mediaPolicyError('http://8.8.8.8/live/1.m3u8', strict), /unencrypted HTTP/i);
  assert.equal(mediaPolicyError('http://8.8.8.8/live/1.m3u8', { allowHttp: true }), '');
  for (const url of [
    'https://127.0.0.1/live/1.m3u8',
    'http://192.168.1.20/live/1.m3u8',
    'https://[::ffff:7f00:1]/live/1.m3u8',
    'https://[2001:2::1]/live/1.m3u8',
    'https://[3fff::1]/live/1.m3u8',
    'https://[2002::1]/live/1.m3u8',
    'rtsp://10.0.0.5/live'
  ]) {
    assert.match(mediaPolicyError(url, strict), /local\/private network/i, url);
    assert.equal(mediaPolicyError(url, { allowLocal: true, allowHttp: url.startsWith('http://') }), '', url);
  }
  assert.match(mediaPolicyError('https://127.0.0.1/live', { allowHttp: true }), /local\/private network/i);
  assert.match(mediaPolicyError('http://8.8.8.8/live', { allowLocal: true }), /unencrypted HTTP/i);
  assert.match(mediaPolicyError('https://198.51.100.1/live', strict), /local\/private network/i);
  assert.match(mediaPolicyError('https://203.0.113.1/live', strict), /local\/private network/i);
  assert.match(mediaPolicyError('https://[2001:db8::1]/live', strict), /local\/private network/i);
  assert.match(mediaPolicyError('rtsp://8.8.8.8/live', strict), /RTSP streams require local\/private network/i);
  assert.match(mediaPolicyError('rtsp://8.8.8.8/live', { allowHttp: true }), /RTSP streams require local\/private network/i);
  assert.equal(mediaPolicyError('rtsp://8.8.8.8/live', { allowLocal: true }), '');
  assert.match(mediaPolicyError('https://8.8.8.8/live', allConsent), /^$/);
  assert.match(mediaPolicyError('file:///etc/passwd', allConsent), /Only HTTP, HTTPS, RTSP, and RTSPS/i);
  assert.match(mediaPolicyError('', allConsent), /no playable URL/i);

  const parsed = parseM3U([
    '#EXTM3U',
    '#EXTINF:-1,Public HTTPS channel',
    'https://8.8.8.8/live/public.m3u8',
    '#EXTINF:-1,Loopback channel',
    'http://127.0.0.1/private.m3u8'
  ].join('\n'));
  assert.equal(mediaPolicyError(parsed.live.list[0].direct_url, strict), '');
  assert.match(mediaPolicyError(parsed.live.list[1].direct_url, strict), /local\/private network/i);
});

