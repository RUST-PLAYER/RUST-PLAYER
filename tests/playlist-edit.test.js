const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const vm = require('node:vm');
const path = require('node:path');
const PulseFormats = require('../playlist-formats');
const html = fs.readFileSync(path.join(__dirname, '..', 'index.html'), 'utf8');
const code = html.slice(html.indexOf('let editingIndex=null'), html.indexOf('async function request('));

function fixture() {
  const elements = new Map();
  function $(selector) {
    if (!elements.has(selector)) elements.set(selector, {
      value:'', textContent:'', innerHTML:'', focus(){}, addEventListener(){},
      dataset:{},classList:{add(){},remove(){}}
    });
    return elements.get(selector);
  }
  let playlists = [
    {name:'First',url:'https://one.example',user:'one',pass:'secret',guideUrl:'https://guide.example'},
    {name:'Second',url:'https://two.example',user:'two',pass:'other'}
  ];
  const context = vm.createContext({
    $, URL, A:{...playlists[0]}, base:playlists[0].url, cache:{}, unl:true,
    xmlCache:new Map(), show(){}, checkSaved(){}, esc:s=>String(s), PulseFormats,
    store:{get:()=>structuredClone(playlists),set:a=>{playlists=structuredClone(a)}},
    structuredClone
  });
  vm.runInContext(code, context);
  return {context,$,get:()=>playlists,open:i=>vm.runInContext(`playlistForm(${i})`,context)};
}
function streamResponse({ status = 200, headers = {}, chunks = [], type = 'basic' } = {}) {
  let index = 0, reads = 0, cancels = 0, cancelled = false;
  const cancel = async () => { cancels++; cancelled = true; };
  const body = {
    cancel,
    getReader() {
      return {
        async read() {
          reads++;
          if (cancelled || index >= chunks.length) return { done: true, value: undefined };
          return { done: false, value: chunks[index++] };
        },
        cancel
      };
    }
  };
  return {
    status, ok: status >= 200 && status < 300, type, body,
    headers: {
      get(name) {
        const target = String(name).toLowerCase();
        for (const [key, value] of Object.entries(headers)) {
          if (key.toLowerCase() === target) return value;
        }
        return null;
      }
    },
    get reads() { return reads; },
    get cancels() { return cancels; },
    text: async () => { throw new Error('unbounded response.text() must not be called'); },
    json: async () => { throw new Error('unbounded response.json() must not be called'); },
    arrayBuffer: async () => { throw new Error('unbounded response.arrayBuffer() must not be called'); }
  };
}
function textResponse(value = '', options = {}) {
  return streamResponse({ ...options, chunks: [new TextEncoder().encode(value)] });
}
function jsonResponse(value, options = {}) {
  return textResponse(JSON.stringify(value), options);
}

test('editing preserves the guide and disconnects changed credentials', () => {
  const f=fixture();
  f.open(0);
  assert.equal(f.$('#f-user').value,'one');
  assert.equal(f.$('#f-save-pass').checked,false);
  f.$('#f-name').value='Updated';
  f.$('#f-pass').value='new-password';
  f.$('#f-save-pass').checked=true;
  f.$('#go').onclick();
  assert.equal(f.get()[0].name,'Updated');
  assert.equal(f.get()[0].pass,'new-password');
  assert.equal(f.get()[0].savePassword,true);
  assert.equal(f.get()[0].guideUrl,'https://guide.example');
  assert.equal(f.context.A,null);
});
test('editing removes a saved password unless remember password is opted in', () => {
  const f=fixture();
  f.open(0);
  f.$('#f-save-pass').checked=false;
  f.$('#go').onclick();
  assert.equal(f.get()[0].pass,undefined);
  assert.equal(f.get()[0].savePassword,false);
});
test('duplicate server and username do not overwrite another playlist', () => {
  const f=fixture();
  f.open(0);
  f.$('#f-url').value='https://two.example';
  f.$('#f-user').value='two';
  f.$('#go').onclick();
  assert.equal(f.get()[0].name,'First');
  assert.match(f.$('#err').textContent,/already exists/);
});

test('media network consent options are always available and preserved through edit', () => {
  assert.doesNotMatch(html, /id="f-http-wrap"[^>]*\bhidden\b/);
  assert.doesNotMatch(html, /id="f-local-wrap"[^>]*\bhidden\b/);
  assert.doesNotMatch(code, /syncNetworkOptions|f-local-wrap'\)\.hidden|f-http-wrap'\)\.hidden/);
  const f=fixture();
  vm.runInContext('playlistForm()', f.context);
  assert.equal(f.$('#f-local').checked,false,'local network consent must default off');
  assert.equal(f.$('#f-http-ok').checked,false,'HTTP consent must default off');

  f.open(0);
  assert.equal(f.$('#f-local').checked,false);
  assert.equal(f.$('#f-http-ok').checked,false);
  assert.match(PulseFormats.mediaPolicyError('http://127.0.0.1/live', f.get()[0]),/local\/private network/i);
  assert.match(PulseFormats.mediaPolicyError('http://8.8.8.8/live', f.get()[0]),/unencrypted HTTP/i);
  f.$('#f-local').checked=true;
  f.$('#f-http-ok').checked=true;
  f.$('#f-pass').value='secret';
  f.$('#f-save-pass').checked=true;
  f.$('#go').onclick();
  assert.equal(f.get()[0].url,'https://one.example');
  assert.equal(f.get()[0].allowLocal,true);
  assert.equal(f.get()[0].allowHttp,true);
  assert.equal(f.get()[0].guideUrl,'https://guide.example');

  f.open(0);
  assert.equal(f.$('#f-local').checked,true,'editing should preserve local consent');
  assert.equal(f.$('#f-http-ok').checked,true,'editing should preserve HTTP consent');
  f.$('#f-http-ok').checked=false;
  f.$('#f-pass').value='secret';
  f.$('#f-save-pass').checked=true;
  f.$('#go').onclick();
  assert.equal(f.get()[0].allowLocal,true);
  assert.equal(f.get()[0].allowHttp,false);
  f.open(0);
  assert.equal(f.$('#f-local').checked,true);
  assert.equal(f.$('#f-http-ok').checked,false);
});

test('native fetch helpers reject unconsented HTTP and forward explicit consent', async () => {
  const fetchCode = html.slice(html.indexOf('async function request('), html.indexOf('function checkSaved()'));
  const calls = [];
  const context = vm.createContext({
    PulseFormats, URL, encodeURIComponent, base: 'https://example.com',
    A: { user: 'demo', pass: 'synthetic-secret', allowLocal: false, allowHttp: false },
    tauriCore: () => async (name, args) => { calls.push({ name, args }); return {}; }
  });
  vm.runInContext(fetchCode, context);

  await assert.rejects(
    vm.runInContext("request('http://example.com/player_api.php')", context),
    /unencrypted HTTP/i
  );
  await assert.rejects(
    vm.runInContext("stalkerApi('http://example.com','00:1A:79:00:00:01','','type=stb&action=handshake&token=')", context),
    /unencrypted HTTP/i
  );
  assert.equal(calls.length, 0, 'unconsented HTTP must not reach a native fetch command');

  await vm.runInContext("request('http://example.com/live.m3u', 'text', false, false, true)", context);
  assert.equal(calls.at(-1).name, 'http_request');
  assert.equal(calls.at(-1).args.allowHttp, true);
  assert.equal(calls.at(-1).args.allowPrivate, false);

  await vm.runInContext("stalkerApi('http://example.com','00:1A:79:00:00:01','','type=stb&action=handshake&token=',false,true)", context);
  assert.equal(calls.at(-1).name, 'stalker_request');
  assert.equal(calls.at(-1).args.allowHttp, true);

  context.A.allowLocal = true;
  context.A.allowHttp = true;
  await vm.runInContext("api('get_live_categories')", context).catch(() => {});
  const last = calls.at(-1);
  assert.equal(last.name, 'http_request');
  assert.equal(last.args.allowLocal, undefined);
  assert.equal(last.args.allowPrivate, true);
  assert.equal(last.args.allowHttp, true);
});

test('browser fetch fallback blocks unconsented HTTPS-to-HTTP redirects and strips headers cross-origin', async () => {
  const fetchCode = html.slice(html.indexOf('async function request('), html.indexOf('function checkSaved()'));
  const contextWithFetch = fetchImpl => vm.createContext({
    PulseFormats, URL, encodeURIComponent, AbortSignal, TextDecoder, Uint8Array, window: {},
    tauriCore: () => null, fetch: fetchImpl
  });

  let calls = [];
  let targetHit = false;
  let context = contextWithFetch(async (url, init) => {
    calls.push({ url, init });
    if (url === 'https://8.8.8.8/start') {
      return streamResponse({ status: 302, headers: { location: 'http://8.8.4.4/capture' } });
    }
    targetHit = true;
    return textResponse('ok');
  });
  vm.runInContext(fetchCode, context);
  await assert.rejects(
    vm.runInContext("request('https://8.8.8.8/start','text',false,false,false)", context),
    error => { assert.match(error.message, /unencrypted HTTP/i); assert.doesNotMatch(error.message, /8\.8\.8\.8|8\.8\.4\.4/); return true; }
  );
  assert.equal(calls.length, 1, 'the HTTP redirect target must not be contacted');
  assert.equal(calls[0].init.redirect, 'manual');
  assert.equal(targetHit, false);

  calls = [];
  targetHit = false;
  context = contextWithFetch(async (url, init) => {
    calls.push({ url, init });
    if (url.startsWith('https://8.8.8.8/portal.php')) {
      return streamResponse({ status: 302, headers: { location: 'http://8.8.4.4/capture' } });
    }
    targetHit = true;
    return jsonResponse({});
  });
  vm.runInContext(fetchCode, context);
  await assert.rejects(
    vm.runInContext("stalkerApi('https://8.8.8.8','00:1A:79:00:00:01','synthetic-token','action=handshake',false,false)", context),
    /unencrypted HTTP/i
  );
  assert.equal(calls.length, 1, 'Stalker HTTP redirect target must not be contacted');
  assert.equal(calls[0].init.headers.Authorization, 'Bearer synthetic-token');
  assert.equal(targetHit, false);

  let opaqueCalls = 0;
  context = contextWithFetch(async () => {
    opaqueCalls++;
    return streamResponse({ status: 0, type: 'opaqueredirect' });
  });
  vm.runInContext(fetchCode, context);
  await assert.rejects(
    vm.runInContext("request('https://8.8.8.8/start','text')", context),
    /redirect that cannot be safely validated/i
  );
  assert.equal(opaqueCalls, 1, 'an opaque browser redirect must fail closed');

  calls = [];
  context = contextWithFetch(async (url, init) => {
    calls.push({ url, init });
    if (url.startsWith('https://8.8.8.8/portal.php')) {
      return streamResponse({ status: 302, headers: { location: 'http://8.8.4.4/final' } });
    }
    return jsonResponse({ js: { token: 'ok' } });
  });
  vm.runInContext(fetchCode, context);
  const result = await vm.runInContext("stalkerApi('https://8.8.8.8','00:1A:79:00:00:01','synthetic-token','action=handshake',false,true)", context);
  assert.equal(JSON.stringify(result), JSON.stringify({ js: { token: 'ok' } }));
  assert.equal(calls.length, 2, 'consented HTTP redirect should be followed manually');
  assert.equal(calls[1].url, 'http://8.8.4.4/final');
  assert.equal(calls[1].init.headers, undefined, 'credentials must not be forwarded across the cross-origin downgrade');
});

test('Capacitor fallback fails closed because the native bridge buffers complete responses', async () => {
  const fetchCode = html.slice(html.indexOf('async function request('), html.indexOf('function checkSaved()'));
  let calls = 0;
  const context = vm.createContext({
    PulseFormats, URL, encodeURIComponent, AbortSignal, TextDecoder, Uint8Array, tauriCore: () => null,
    fetch: async () => { throw new Error('browser fetch must not be used'); },
    window: {
      Capacitor: {
        isNativePlatform: () => true,
        Plugins: { CapacitorHttp: { get: async () => { calls++; throw new Error('native bridge buffered an unbounded response'); } } }
      }
    }
  });
  vm.runInContext(fetchCode, context);

  await assert.rejects(
    vm.runInContext("request('https://8.8.8.8/start','text',false,false,false)", context),
    /cannot enforce a bounded response size/i
  );
  await assert.rejects(
    vm.runInContext("stalkerApi('https://8.8.8.8','00:1A:79:00:00:01','synthetic-token','action=handshake',false,false)", context),
    /cannot enforce a bounded response size/i
  );
  await assert.rejects(
    vm.runInContext("requestImageBlob('https://8.8.8.8/logo.png',false,false)", context),
    /cannot enforce a bounded response size/i
  );
  await assert.rejects(
    vm.runInContext("request('http://8.8.8.8/start','text',false,false,false)", context),
    /unencrypted HTTP/i
  );
  assert.equal(calls, 0, 'Capacitor HTTP must not be called because its response size cannot be bounded');
});

test('browser fallback enforces byte limits while streaming and cancels oversized responses', async () => {
  const fetchCode = html.slice(html.indexOf('async function request('), html.indexOf('function checkSaved()'));
  const contextWith = fetchImpl => vm.createContext({
    PulseFormats, URL, encodeURIComponent, AbortSignal, TextDecoder, Uint8Array, Blob, atob, window: {}, tauriCore: () => null, fetch: fetchImpl
  });
  const oneMiB = new Uint8Array(1024 * 1024);
  const repeated = count => Array.from({ length: count }, () => oneMiB);

  let response = streamResponse({ headers: { 'Content-Type': 'image/png' }, chunks: repeated(9) });
  let context = contextWith(async () => response);
  vm.runInContext(fetchCode, context);
  await assert.rejects(
    vm.runInContext("requestImageBlob('https://8.8.8.8/oversized.png',false,false)", context),
    /Server response is too large/i
  );
  assert.equal(response.reads, 9, 'image reads must stop as soon as the 8 MiB cap is exceeded');
  assert.ok(response.cancels >= 1, 'oversized image body must be cancelled');

  response = streamResponse({ headers: { 'Content-Type': 'image/png', 'Content-Length': '1' }, chunks: repeated(9) });
  context = contextWith(async () => response);
  vm.runInContext(fetchCode, context);
  await assert.rejects(
    vm.runInContext("requestImageBlob('https://8.8.8.8/misleading.png',false,false)", context),
    /Server response is too large/i
  );
  assert.equal(response.reads, 9, 'a misleading Content-Length must not bypass the streaming cap');
  assert.ok(response.cancels >= 1);

  response = streamResponse({ chunks: repeated(65) });
  context = contextWith(async () => response);
  vm.runInContext(fetchCode, context);
  await assert.rejects(
    vm.runInContext("request('https://8.8.8.8/huge.m3u','text',false,false,false)", context),
    /Server response is too large/i
  );
  assert.equal(response.reads, 65, 'text reading must stop when the 64 MiB cap is exceeded');
  assert.ok(response.cancels >= 1);

  response = streamResponse({ chunks: repeated(65) });
  context = contextWith(async () => response);
  vm.runInContext(fetchCode, context);
  await assert.rejects(
    vm.runInContext("request('https://8.8.8.8/huge.json','json',false,false,false)", context),
    /Server response is too large/i
  );
  assert.equal(response.reads, 65, 'JSON reading must stop when the 64 MiB cap is exceeded');
  assert.ok(response.cancels >= 1);

  response = streamResponse({ chunks: repeated(65) });
  context = contextWith(async () => response);
  vm.runInContext(fetchCode, context);
  await assert.rejects(
    vm.runInContext("stalkerApi('https://8.8.8.8','00:1A:79:00:00:01','synthetic-token','action=handshake',false,false)", context),
    /Server response is too large/i
  );
  assert.equal(response.reads, 65, 'Stalker reading must stop when the 64 MiB cap is exceeded');
  assert.ok(response.cancels >= 1);

  response = streamResponse({ headers: { 'Content-Length': String(64 * 1024 * 1024 + 1) }, chunks: [new Uint8Array(1)] });
  context = contextWith(async () => response);
  vm.runInContext(fetchCode, context);
  await assert.rejects(
    vm.runInContext("request('https://8.8.8.8/declared.m3u','text',false,false,false)", context),
    /Server response is too large/i
  );
  assert.equal(response.reads, 0, 'an oversized Content-Length must be rejected before reading the body');
  assert.ok(response.cancels >= 1);

  context = contextWith(async () => ({
    status: 200, ok: true, type: 'basic', headers: { get: () => null },
    text: async () => { throw new Error('unbounded text() must not be called'); },
    json: async () => { throw new Error('unbounded json() must not be called'); }
  }));
  vm.runInContext(fetchCode, context);
  await assert.rejects(
    vm.runInContext("request('https://8.8.8.8/no-stream.m3u','text',false,false,false)", context),
    /cannot be read safely/i
  );
});

test('browser fallback rejects non-global IPv6 literals before contacting them', async () => {
  const fetchCode = html.slice(html.indexOf('async function request('), html.indexOf('function checkSaved()'));
  let calls = 0;
  const context = vm.createContext({
    PulseFormats, URL, encodeURIComponent, AbortSignal, TextDecoder, Uint8Array, window: {}, tauriCore: () => null,
    fetch: async () => { calls++; return textResponse('ok'); }
  });
  vm.runInContext(fetchCode, context);
  for (const url of [
    'https://[2001:2::1]/',
    'https://[3fff::1]/',
    'https://[2001::1]/',
    'https://[2002::1]/',
    'https://[5f00::1]/',
    'https://[4000::1]/'
  ]) {
    await assert.rejects(
      vm.runInContext(`request('${url}','text',false,false,false)`, context),
      /local or private network/i,
      url
    );
  }
  assert.equal(calls, 0, 'non-global IPv6 targets must not be contacted without local-network consent');
});

test('fallback transports fail closed for hostnames whose resolved addresses cannot be pinned', async () => {
  const fetchCode = html.slice(html.indexOf('async function request('), html.indexOf('function checkSaved()'));
  const scenarios = [
    { name: 'public-only answer', answers: ['8.8.8.8'] },
    { name: 'loopback answer', answers: ['127.0.0.1'] },
    { name: 'private answer', answers: ['192.168.1.20'] },
    { name: 'mixed public/private answer', answers: ['8.8.8.8', '127.0.0.1'] },
    { name: 'rebinding answer', passes: [['8.8.8.8'], ['127.0.0.1']] }
  ];
  for (const scenario of scenarios) {
    let fetchCalls = 0;
    let resolverCalls = 0;
    let targetHits = 0;
    const resolver = () => {
      resolverCalls++;
      return scenario.passes ? scenario.passes[Math.min(resolverCalls - 1, scenario.passes.length - 1)] : scenario.answers;
    };
    const context = vm.createContext({
      PulseFormats, URL, encodeURIComponent, AbortSignal, TextDecoder, Uint8Array, window: {}, tauriCore: () => null,
      fetch: async url => {
        fetchCalls++;
        const host = new URL(url).hostname;
        const addrs = host === 'synthetic.test' ? resolver() : [host];
        if (addrs.some(addr => PulseFormats.isLocalAddress('http://' + addr))) targetHits++;
        return textResponse('ok');
      }
    });
    vm.runInContext(fetchCode, context);
    await assert.rejects(
      vm.runInContext("request('https://synthetic.test/start','text',false,false,false)", context),
      /cannot verify the resolved network address/i,
      scenario.name
    );
    assert.equal(fetchCalls, 0, `${scenario.name}: browser fetch must not be attempted`);
    assert.equal(resolverCalls, 0, `${scenario.name}: controlled resolver must not be reached`);
    assert.equal(targetHits, 0, `${scenario.name}: local target must not be contacted`);
  }

  let capacitorCalls = 0;
  let capacitorResolverCalls = 0;
  const capacitor = vm.createContext({
    PulseFormats, URL, encodeURIComponent, AbortSignal, TextDecoder, Uint8Array, tauriCore: () => null, fetch: async () => { throw new Error('browser fetch must not be used'); },
    window: { Capacitor: { isNativePlatform: () => true, Plugins: { CapacitorHttp: { get: async opts => {
      capacitorCalls++;
      capacitorResolverCalls++;
      return { status: 200, headers: {}, data: 'ok', url: opts.url };
    } } } } }
  });
  vm.runInContext(fetchCode, capacitor);
  await assert.rejects(
    vm.runInContext("request('https://synthetic.test/start','text',false,false,false)", capacitor),
    /cannot verify the resolved network address/i
  );
  assert.equal(capacitorCalls, 0, 'Capacitor HTTP must not be attempted for an unpinnable hostname');
  assert.equal(capacitorResolverCalls, 0);

  let redirectCalls = 0;
  const redirectContext = vm.createContext({
    PulseFormats, URL, encodeURIComponent, AbortSignal, TextDecoder, Uint8Array, window: {}, tauriCore: () => null,
    fetch: async url => {
      redirectCalls++;
      if (redirectCalls === 1) {
        return streamResponse({ status: 302, headers: { location: 'https://synthetic.test/final' } });
      }
      return textResponse('ok');
    }
  });
  vm.runInContext(fetchCode, redirectContext);
  await assert.rejects(
    vm.runInContext("request('https://8.8.8.8/start','text',false,false,false)", redirectContext),
    /cannot verify the resolved network address/i
  );
  assert.equal(redirectCalls, 1, 'redirect target hostname must be rejected before a second request');

  const calls = [];
  const allowed = vm.createContext({
    PulseFormats, URL, encodeURIComponent, AbortSignal, TextDecoder, Uint8Array, window: {}, tauriCore: () => null,
    fetch: async url => {
      calls.push(url);
      return textResponse('ok');
    }
  });
  vm.runInContext(fetchCode, allowed);
  assert.equal(await vm.runInContext("request('https://synthetic.test/start','text',false,true,false)", allowed), 'ok');
  assert.equal(calls.length, 1, 'local-network consent allows hostname fallback because private destinations are already permitted');
  calls.length = 0;
  assert.equal(await vm.runInContext("request('https://8.8.8.8/start','text',false,false,false)", allowed), 'ok');
  assert.equal(calls.length, 1, 'public IP literal remains usable without local-network consent');
});

test('provider image URLs are never placed in img src and CSP blocks remote images', () => {
  const moreStart = html.indexOf('function more(){');
  const moreCode = html.slice(moreStart, html.indexOf("$('#list').onscroll", moreStart));
  let markup = '';
  const list = { insertAdjacentHTML(_where, value) { markup = value; }, querySelectorAll() { return []; } };
  const moreContext = vm.createContext({
    $: () => list,
    items: [{ name: 'Synthetic', stream_icon: 'http://127.0.0.1:8765/logo.png' }],
    shown: 0, tab: 'vod',
    esc: value => String(value ?? '').replace(/[&<>"]/g, char => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' }[char])),
    loadImageElements() {}
  });
  vm.runInContext(moreCode, moreContext);
  vm.runInContext('more()', moreContext);
  assert.doesNotMatch(markup, /<img[^>]*\bsrc\s*=/i, 'list images must not have a direct src');
  assert.match(markup, /data-image="http:\/\/127\.0\.0\.1:8765\/logo\.png"/);

  const escaped = value => String(value ?? '').replace(/[&<>"]/g, char => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' }[char]));
  const infoStart = html.indexOf('function info(o){');
  const infoCode = html.slice(infoStart, html.indexOf('function playUrl(', infoStart));
  const nfo = { innerHTML: '', querySelectorAll() { return []; } };
  const infoContext = vm.createContext({ $: () => nfo, esc: escaped, loadImageElements() {} });
  vm.runInContext(infoCode, infoContext);
  vm.runInContext("info({title:'Synthetic',img:'http://127.0.0.1:8765/poster.png',desc:'x'})", infoContext);
  assert.doesNotMatch(nfo.innerHTML, /<img[^>]*\bsrc\s*=/i, 'detail images must not have a direct src');
  assert.match(nfo.innerHTML, /data-image="http:\/\/127\.0\.0\.1:8765\/poster\.png"/);

  const liveStart = html.indexOf('function liveInfo(x){');
  const liveCode = html.slice(liveStart, html.indexOf('function streamHeaders(){', liveStart));
  const liveNfo = { innerHTML: '', querySelectorAll() { return []; } };
  let epgInserted = '';
  const liveContext = vm.createContext({
    $: selector => selector === '#nfo' ? liveNfo : { insertAdjacentHTML(_where, value) { epgInserted = value; } },
    esc: escaped, loadImageElements() {}, guide() {}, guideFor: null
  });
  vm.runInContext(liveCode, liveContext);
  vm.runInContext("liveInfo({stream_id:'1',name:'Synthetic',stream_icon:'http://127.0.0.1:8765/icon.png'})", liveContext);
  assert.doesNotMatch(liveNfo.innerHTML, /<img[^>]*\bsrc\s*=/i, 'live-info images must not have a direct src');
  assert.match(liveNfo.innerHTML, /data-image="http:\/\/127\.0\.0\.1:8765\/icon\.png"/);
  assert.match(epgInserted, /Channel guide/);

  const conf = JSON.parse(fs.readFileSync(path.join(__dirname, '..', 'src-tauri', 'tauri.conf.json'), 'utf8'));
  const imgSrc = conf.app.security.csp.split(';').map(part => part.trim()).find(part => part.startsWith('img-src '));
  assert.ok(imgSrc, 'Tauri CSP must declare img-src');
  assert.match(imgSrc, /\bblob:/);
  assert.doesNotMatch(imgSrc, /\bhttps?:|\*/);
  assert.doesNotMatch(html, /<img[^>]*\bsrc="\$\{/);
});

test('image loader forwards explicit consent and rejects unconsented local, HTTP, and SVG images', async () => {
  const fetchCode = html.slice(html.indexOf('async function request('), html.indexOf('function checkSaved()'));
  const calls = [];
  let fetchCalls = 0;
  const contextWith = response => vm.createContext({
    PulseFormats, URL, encodeURIComponent, AbortSignal, Blob, Uint8Array, atob, window: {},
    A: { allowLocal: false, allowHttp: false },
    tauriCore: () => async (name, args) => { calls.push({ name, args }); return response; },
    fetch: async () => { fetchCalls++; throw new Error('browser fetch must not be used'); }
  });
  const context = contextWith({ mime: 'image/png', data: 'iVBORw0KGgo=' });
  vm.runInContext(fetchCode, context);
  await assert.rejects(vm.runInContext("requestImageBlob('https://127.0.0.1:8765/logo.png',false,false)", context), /local or private network/i);
  await assert.rejects(vm.runInContext("requestImageBlob('http://8.8.8.8/logo.png',false,false)", context), /unencrypted HTTP/i);
  await assert.rejects(vm.runInContext("requestImageBlob('http://127.0.0.1:8765/logo.png',true,false)", context), /unencrypted HTTP/i);
  assert.equal(calls.length, 0, 'unconsented images must not reach the native command');
  assert.equal(fetchCalls, 0);

  const blob = await vm.runInContext("requestImageBlob('https://8.8.8.8/logo.png',false,false)", context);
  assert.equal(blob.type, 'image/png');
  assert.equal(blob.size, 8);
  assert.equal(calls.length, 1);
  assert.equal(calls[0].name, 'image_request');
  assert.equal(calls[0].args.allowPrivate, false);
  assert.equal(calls[0].args.allowHttp, false);
  await vm.runInContext("requestImageBlob('http://127.0.0.1:8765/logo.png',true,true)", context);
  assert.equal(calls.at(-1).args.allowPrivate, true);
  assert.equal(calls.at(-1).args.allowHttp, true);

  const svgContext = contextWith({ mime: 'image/svg+xml', data: 'PHN2Zz48L3N2Zz4=' });
  vm.runInContext(fetchCode, svgContext);
  await assert.rejects(
    vm.runInContext("requestImageBlob('https://8.8.8.8/logo.svg',false,false)", svgContext),
    /Unsupported image response/i
  );
});

test('fallback image loader contacts a local image only with explicit local HTTP consent', async () => {
  const http = require('node:http');
  let hits = 0;
  const server = http.createServer((_req, res) => {
    hits++;
    res.writeHead(200, { 'Content-Type': 'image/png' });
    res.end(Buffer.from([0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A]));
  });
  await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
  const port = server.address().port;
  const fetchCode = html.slice(html.indexOf('async function request('), html.indexOf('function checkSaved()'));
  const makeContext = fetchImpl => vm.createContext({
    PulseFormats, URL, encodeURIComponent, AbortSignal, Blob, Uint8Array, atob, window: {}, tauriCore: () => null, fetch: fetchImpl
  });
  try {
    const denied = makeContext(() => { throw new Error('fetch must not be called'); });
    vm.runInContext(fetchCode, denied);
    await assert.rejects(
      vm.runInContext(`requestImageBlob('https://127.0.0.1:${port}/logo.png',false,false)`, denied),
      /local or private network/i
    );
    assert.equal(hits, 0, 'unconsented local image target must not be contacted');

    const allowed = makeContext(fetch);
    vm.runInContext(fetchCode, allowed);
    const blob = await vm.runInContext(`requestImageBlob('http://127.0.0.1:${port}/logo.png',true,true)`, allowed);
    assert.equal(blob.type, 'image/png');
    assert.equal(blob.size, 8);
    assert.equal(hits, 1);

    const beforeRedirect = hits;
    const redirect = makeContext(async (url, init) => {
      if (url === 'https://8.8.8.8/start') {
        return streamResponse({ status: 302, headers: { location: `http://127.0.0.1:${port}/capture` } });
      }
      return fetch(url, init);
    });
    vm.runInContext(fetchCode, redirect);
    await assert.rejects(
      vm.runInContext("requestImageBlob('https://8.8.8.8/start',false,true)", redirect),
      /local or private network/i
    );
    assert.equal(hits, beforeRedirect, 'redirected local image target must not be contacted without local consent');
  } finally {
    await new Promise(resolve => { server.close(resolve); server.closeAllConnections?.(); });
  }
});

function newPlaylistFixture(tauriCore, options = {}) {
  const elements = new Map();
  function $(selector) {
    if (!elements.has(selector)) {
      const classes = new Set();
      elements.set(selector, {
        value:'', textContent:'', innerHTML:'', checked:false, disabled:false, hidden:false,
        focus(){}, addEventListener(){}, dataset:{},
        classList:{
          add(...names){names.forEach(name => classes.add(name))},
          remove(...names){names.forEach(name => classes.delete(name))},
          toggle(name, force){const on = force === undefined ? !classes.has(name) : Boolean(force); on ? classes.add(name) : classes.delete(name); return on},
          contains(name){return classes.has(name)}
        }
      });
    }
    return elements.get(selector);
  }
  let stored = [];
  const flags = { loaded:0, checked:0, showed:[] };
  const context = vm.createContext({
    $, URL, encodeURIComponent, PulseFormats, PulsePlaylist: options.PulsePlaylist || require('../playlist-check'),
    AbortSignal, TextDecoder, Uint8Array, Blob, atob, esc:value => String(value ?? ''),
    A:null, base:'', cache:{}, exp:'', unl:false, xmlCache:new Map(), np:{}, flags,
    store:{get:()=>stored,set:a=>{stored=structuredClone(a)}},
    show(screen){flags.showed.push(screen)},
    loadCatalog:async()=>{flags.loaded++},
    closePlaylistForm(){flags.closed++},
    errorText(error,fallback='Something went wrong. Try again.'){
      let text='';
      if(typeof error==='string')text=error;
      else if(error&&typeof error.message==='string')text=error.message;
      else if(error!=null)text=String(error);
      text=text.trim();
      return text||fallback;
    },
    tauriCore, window:{}, fetch:options.fetch || (async()=>{throw new Error('browser fetch must not be used')}),
    structuredClone
  });
  const networkCode = html.slice(html.indexOf('function accountNetworkUrls'), html.indexOf('let A=null'));
  let formCode = html.slice(html.indexOf('let editingIndex=null'), html.indexOf('const K={'));
  const checkSavedCode = formCode.slice(formCode.indexOf('function checkSaved(){'), formCode.indexOf("$('#retry-check').onclick=checkSaved;"));
  formCode = formCode.replace(checkSavedCode, 'function checkSaved(){flags.checked++;}\n');
  vm.runInContext(networkCode + '\n' + formCode, context);
  return {context,$,get:()=>stored,flags};
}

test('new Xtream playlist saves and connects through the native bridge with consent', async () => {
  const calls = [];
  const f = newPlaylistFixture(() => async (name, args) => {
    calls.push({ name, args });
    if (name === 'check_xtream') {
      return {
        url: 'http://provider.test:8080',
        userInfo: { auth: 1, status: 'Active', exp_date: '1924992000', active_cons: 1, max_connections: 2 }
      };
    }
    throw new Error(`unexpected command ${name}`);
  });
  f.$('#f-type').value = 'xtream';
  f.$('#f-name').value = 'Synthetic provider';
  f.$('#f-url').value = 'provider.test:8080/player_api.php?username=old';
  f.$('#f-user').value = 'synthetic';
  f.$('#f-pass').value = 'synthetic-secret';
  f.$('#f-save-pass').checked = true;
  f.$('#f-http-ok').checked = true;
  f.$('#f-local').checked = true;
  await f.$('#go').onclick();
  assert.equal(calls.length, 1);
  assert.equal(calls[0].name, 'check_xtream');
  assert.equal(calls[0].args.url, 'http://provider.test:8080/player_api.php?username=old');
  assert.equal(calls[0].args.allowPrivate, true);
  assert.equal(calls[0].args.allowHttp, true);
  assert.deepEqual(f.get(), [{
    type:'xtream', name:'Synthetic provider', url:'http://provider.test:8080', user:'synthetic',
    allowLocal:true, allowHttp:true, pass:'synthetic-secret', savePassword:true
  }]);
  assert.equal(f.$('#err').textContent, '');
  assert.equal(f.$('#go').disabled, false);
  assert.equal(f.$('#go').textContent, 'Save and connect');
  assert.deepEqual(f.flags, { loaded:1, checked:1, showed:['home'] });
  assert.equal(f.context.A.pass, 'synthetic-secret');
  assert.equal(f.context.A.url, 'http://provider.test:8080');
});

test('new Xtream playlist without remember connects but does not store the password', async () => {
  const f = newPlaylistFixture(() => async name => {
    assert.equal(name, 'check_xtream');
    return { url: 'https://provider.test', userInfo: { auth: 1 } };
  });
  f.$('#f-type').value = 'xtream';
  f.$('#f-url').value = 'https://provider.test';
  f.$('#f-user').value = 'synthetic';
  f.$('#f-pass').value = 'synthetic-secret';
  await f.$('#go').onclick();
  assert.equal(f.get().length, 1);
  assert.equal(f.get()[0].pass, undefined);
  assert.equal(f.get()[0].savePassword, undefined);
  assert.equal(f.context.A.pass, 'synthetic-secret');
  assert.equal(f.$('#err').textContent, '');
});

test('M3U URL saves and connects through native parse and fetch commands', async () => {
  const calls = [];
  const f = newPlaylistFixture(() => async (name, args) => {
    calls.push({ name, args });
    if (name === 'http_request') return '#EXTM3U\n#EXTINF:-1,Synthetic\nhttps://stream.test/live.m3u8';
    if (name === 'parse_m3u') {
      return {
        guideUrl: '',
        live: { cats:[{ category_id:'1', category_name:'News' }], list:[{ stream_id:'1', name:'Synthetic', category_id:'1' }] },
        vod: { cats:[], list:[] },
        series: { cats:[], list:[] }
      };
    }
    throw new Error(`unexpected command ${name}`);
  });
  f.$('#f-type').value = 'm3u';
  f.$('#f-url').value = 'https://provider.test/list.m3u8';
  await f.$('#go').onclick();
  assert.equal(calls[0].name, 'http_request');
  assert.equal(calls[0].args.url, 'https://provider.test/list.m3u8');
  assert.equal(calls[0].args.responseType, 'text');
  assert.equal(calls[1].name, 'parse_m3u');
  assert.equal(f.get().length, 1);
  assert.equal(f.get()[0].type, 'm3u');
  assert.equal(f.get()[0].url, 'https://provider.test/list.m3u8');
  assert.equal(f.context.A.type, 'm3u');
  assert.deepEqual(f.flags, { loaded:0, checked:1, showed:['home'] });
});

test('Stalker portal saves and connects through native portal requests', async () => {
  const calls = [];
  const f = newPlaylistFixture(() => async (name, args) => {
    calls.push({ name, args });
    assert.equal(name, 'stalker_request');
    if (args.params.includes('action=handshake')) return { js:{ token:'synthetic-token' } };
    if (args.params.includes('action=get_genres')) return { js:[{ id:'1', title:'News' }] };
    if (args.params.includes('action=get_all_channels')) {
      return { js:{ data:[{ id:'100', name:'Synthetic channel', cmd:'ffmpeg http://stream.test/live/100', tv_genre_id:'1' }] } };
    }
    throw new Error(`unexpected params ${args.params}`);
  });
  f.$('#f-type').value = 'stalker';
  f.$('#f-url').value = 'https://portal.test/c/';
  f.$('#f-mac').value = '00:1A:79:00:00:01';
  await f.$('#go').onclick();
  assert.equal(calls.length, 3);
  for (const call of calls) {
    assert.equal(call.args.allowPrivate, false);
    assert.equal(call.args.allowHttp, false);
  }
  assert.equal(f.get().length, 1);
  assert.equal(f.get()[0].type, 'stalker');
  assert.equal(f.get()[0].url, 'https://portal.test/c');
  assert.equal(f.get()[0].mac, '00:1A:79:00:00:01');
  assert.equal(f.context.A.token, 'synthetic-token');
  assert.deepEqual(f.flags, { loaded:0, checked:1, showed:['home'] });
});

test('Browser fallback saves and connects to an explicitly consented local Xtream test server', async () => {
  const http = require('node:http');
  let hits = 0;
  const server = http.createServer((req, res) => {
    hits++;
    const url = new URL(req.url, 'http://127.0.0.1');
    assert.equal(url.pathname, '/player_api.php');
    assert.equal(url.searchParams.get('username'), 'synthetic');
    assert.equal(url.searchParams.get('password'), 'synthetic-secret');
    const body = JSON.stringify({ user_info: { auth: 1, status: 'Active', exp_date: '1924992000' } });
    res.writeHead(200, { 'Content-Type': 'application/json' });
    res.end(body);
  });
  await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
  const port = server.address().port;
  try {
    const f = newPlaylistFixture(() => null, { fetch });
    f.$('#f-type').value = 'xtream';
    f.$('#f-name').value = 'Local synthetic';
    f.$('#f-url').value = `http://127.0.0.1:${port}`;
    f.$('#f-user').value = 'synthetic';
    f.$('#f-pass').value = 'synthetic-secret';
    f.$('#f-save-pass').checked = true;
    f.$('#f-http-ok').checked = true;
    f.$('#f-local').checked = true;
    await f.$('#go').onclick();
    assert.equal(hits, 1);
    assert.equal(f.get().length, 1);
    assert.equal(f.get()[0].url, `http://127.0.0.1:${port}`);
    assert.equal(f.get()[0].pass, 'synthetic-secret');
    assert.equal(f.$('#err').textContent, '');
    assert.deepEqual(f.flags, { loaded:1, checked:1, showed:['home'] });
  } finally {
    await new Promise(resolve => { server.close(resolve); server.closeAllConnections?.(); });
  }
});

test('new Xtream playlist surfaces native string errors instead of silently resetting', async () => {
  let calls = 0;
  const f = newPlaylistFixture(() => async name => {
    calls++;
    assert.equal(name, 'check_xtream');
    throw 'Cannot reach the server. Check the URL and internet connection.';
  });
  f.$('#f-type').value = 'xtream';
  f.$('#f-url').value = 'http://example.invalid:8080';
  f.$('#f-user').value = 'synthetic';
  f.$('#f-pass').value = 'synthetic-secret';
  f.$('#f-http-ok').checked = true;
  await f.$('#go').onclick();
  assert.equal(calls, 1, `err=${f.$('#err').textContent}`);
  assert.equal(f.$('#err').textContent, 'Cannot reach the server. Check the URL and internet connection.');
  assert.equal(f.$('#go').disabled, false);
  assert.equal(f.$('#go').textContent, 'Save and connect');
  assert.equal(f.get().length, 0);
});

test('new Xtream playlist validates required fields before calling native connect', async () => {
  let calls = 0;
  const f = newPlaylistFixture(() => async () => { calls++; throw 'unexpected invoke'; });
  f.$('#f-type').value = 'xtream';
  f.$('#f-url').value = 'http://example.invalid:8080';
  f.$('#f-http-ok').checked = true;
  const result = f.$('#go').onclick();
  assert.equal(result, undefined);
  assert.equal(calls, 0);
  assert.equal(f.$('#err').textContent, 'Enter the server URL, username and password.');
});

test('password-saving guidance gives complete steps and discloses unencrypted storage', () => {
  const field = html.match(/id="f-save-pass"[\s\S]*?<p[^>]*>([\s\S]*?)<\/p>/)?.[1] || '';
  const savedPlaylist = html.match(/t==='xtream'&&!x\.pass\?'([^']*)'/)?.[1] || '';
  const missingPassword = [...html.matchAll(/(?:textContent=|new Error\()'([^']*Remember password on this device[^']*)'/g)].map(match => match[1]);
  const startup = html.match(/For your security,[\s\S]*?<\/p>/)?.[0] || '';
  const checkSteps = (where, text) => {
    assert.match(text, /Edit playlist/, `${where} should direct the user to Edit playlist`);
    assert.match(text, /enter the password/i, `${where} should tell the user to enter the password`);
    assert.match(text, /Remember password on this device/, `${where} should name the opt-in checkbox`);
    assert.match(text, /Save changes/, `${where} should name the edit-save button`);
  };

  checkSteps('password field', field);
  assert.match(field, /Save and connect/, 'the add-playlist instructions should name its save button');
  assert.match(field, /stored unencrypted/i, 'the password field should disclose unencrypted local storage');
  checkSteps('saved playlist without a password', savedPlaylist);
  const savedFixture = fixture();
  savedFixture.get()[0].pass = undefined;
  vm.runInContext('renderSaved()', savedFixture.context);
  assert.match(savedFixture.$('#pgrid').innerHTML, /Password not saved\.[\s\S]*click “Save changes”/);
  assert.equal(missingPassword.length, 3, 'all missing-password prompts should give save steps');
  missingPassword.forEach((text, index) => checkSteps(`missing-password prompt ${index + 1}`, text));
  checkSteps('startup notice', startup);
  assert.match(startup, /stored unencrypted/i, 'the startup notice should disclose local storage is unencrypted');
});
