const fs = require('node:fs');
const path = require('node:path');
const root = path.resolve(__dirname, '..');
const out = path.join(root, 'tauri-dist');
fs.rmSync(out, { recursive: true, force: true });
fs.mkdirSync(out, { recursive: true });

const directAssets = [
  'guide.js',
  'fullscreen.js',
  'playback.js',
  'playlist-check.js',
  'playlist-formats.js',
  'logo.svg',
  'mobile/mobile.css',
  'mobile/mobile.js'
];
for (const file of directAssets) {
  const dest = path.join(out, file);
  fs.mkdirSync(path.dirname(dest), { recursive: true });
  fs.copyFileSync(path.join(root, file), dest);
}

const vendorAssets = [
  'node_modules/hls.js/dist/hls.min.js',
  'node_modules/mpegts.js/dist/mpegts.js',
  'node_modules/@fontsource/ibm-plex-sans/files/ibm-plex-sans-latin-400-normal.woff2',
  'node_modules/@fontsource/ibm-plex-sans/files/ibm-plex-sans-latin-500-normal.woff2',
  'node_modules/@fontsource/ibm-plex-mono/files/ibm-plex-mono-latin-400-normal.woff2'
];
for (const file of vendorAssets) {
  const rel = file.replace(/^node_modules\//, 'vendor/');
  const dest = path.join(out, rel);
  fs.mkdirSync(path.dirname(dest), { recursive: true });
  fs.copyFileSync(path.join(root, file), dest);
}

let html = fs.readFileSync(path.join(root, 'index.html'), 'utf8');
html = html.replace(/node_modules\//g, 'vendor/');
html = html.replace('</head>', '<link rel="stylesheet" href="mobile/mobile.css"><script defer src="mobile/mobile.js"></script></head>');
fs.writeFileSync(path.join(out, 'index.html'), html);
console.log('Tauri web assets built in tauri-dist/');
