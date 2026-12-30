const test = require('node:test');
const assert = require('node:assert/strict');
const http = require('node:http');
const { spawn } = require('node:child_process');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');

const root = path.join(__dirname, '..');
const script = path.join(root, 'scripts', 'virustotal-scan.mjs');

function runScript(env) {
  return new Promise((resolve, reject) => {
    const child = spawn(process.execPath, [script], {
      cwd: root,
      env: { ...process.env, ...env },
      stdio: ['ignore', 'pipe', 'pipe']
    });
    let stdout = '';
    let stderr = '';
    child.stdout.on('data', (chunk) => { stdout += chunk; });
    child.stderr.on('data', (chunk) => { stderr += chunk; });
    child.on('error', reject);
    child.on('close', (code) => resolve({ code, stdout, stderr }));
  });
}

test('VirusTotal scan skips cleanly when the repository secret is missing', async () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'rust-player-vt-skip-'));
  const summary = path.join(dir, 'summary.md');
  try {
    const result = await runScript({
      VIRUSTOTAL_API_KEY: '',
      RELEASE_TAG: 'rust-v0.0.0-test',
      GITHUB_STEP_SUMMARY: summary
    });
    assert.equal(result.code, 0, result.stderr);
    assert.match(fs.readFileSync(summary, 'utf8'), /VIRUSTOTAL_API_KEY/);
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
});

test('VirusTotal scan checks release assets and appends results to release notes', async () => {
  const assetBytes = Buffer.from('synthetic release artifact for local test only');
  const requests = [];
  let patchedBody = null;
  const server = http.createServer((req, res) => {
    const chunks = [];
    req.on('data', (chunk) => chunks.push(chunk));
    req.on('end', () => {
      const body = Buffer.concat(chunks);
      requests.push(`${req.method} ${req.url}`);
      if (req.method === 'GET' && req.url === '/repos/RUST-PLAYER/RUST-PLAYER/releases/tags/rust-v0.0.0-test') {
        res.writeHead(200, { 'content-type': 'application/json' });
        res.end(JSON.stringify({
          id: 42,
          tag_name: 'rust-v0.0.0-test',
          body: 'Existing release notes\n',
          assets: [{
            id: 7,
            name: 'rust-player-test.apk',
            size: assetBytes.length,
            digest: null,
            browser_download_url: `http://127.0.0.1:${server.address().port}/asset.apk`
          }]
        }));
      } else if (req.method === 'GET' && req.url === '/asset.apk') {
        res.writeHead(200, { 'content-type': 'application/octet-stream' });
        res.end(assetBytes);
      } else if (req.method === 'GET' && req.url.startsWith('/api/v3/files/')) {
        res.writeHead(404, { 'content-type': 'application/json' });
        res.end(JSON.stringify({ error: { code: 'NotFoundError' } }));
      } else if (req.method === 'POST' && req.url === '/api/v3/files') {
        res.writeHead(200, { 'content-type': 'application/json' });
        res.end(JSON.stringify({ data: { id: 'analysis-test' } }));
      } else if (req.method === 'GET' && req.url === '/api/v3/analyses/analysis-test') {
        res.writeHead(200, { 'content-type': 'application/json' });
        res.end(JSON.stringify({
          data: { attributes: { status: 'completed', stats: { malicious: 0, suspicious: 0, undetected: 60, harmless: 5, timeout: 0, failure: 0 } } }
        }));
      } else if (req.method === 'PATCH' && req.url === '/repos/RUST-PLAYER/RUST-PLAYER/releases/42') {
        patchedBody = JSON.parse(body.toString());
        res.writeHead(200, { 'content-type': 'application/json' });
        res.end('{}');
      } else {
        res.writeHead(500, { 'content-type': 'text/plain' });
        res.end(`unexpected request ${req.method} ${req.url}`);
      }
    });
  });

  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'rust-player-vt-'));
  const summary = path.join(dir, 'summary.md');
  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  try {
    const result = await runScript({
      VIRUSTOTAL_API_BASE: `http://127.0.0.1:${server.address().port}/api/v3`,
      GITHUB_API_BASE: `http://127.0.0.1:${server.address().port}`,
      VIRUSTOTAL_API_KEY: 'synthetic-test-key',
      GITHUB_TOKEN: 'synthetic-token',
      GITHUB_REPOSITORY: 'RUST-PLAYER/RUST-PLAYER',
      RELEASE_TAG: 'rust-v0.0.0-test',
      GITHUB_STEP_SUMMARY: summary
    });
    assert.equal(result.code, 0, result.stderr);
    assert.ok(!result.stdout.includes('synthetic-test-key'));
    assert.ok(!result.stderr.includes('synthetic-test-key'));
    assert.match(fs.readFileSync(summary, 'utf8'), /VirusTotal scan results/);
    assert.match(patchedBody.body, /^Existing release notes/);
    assert.match(patchedBody.body, /rust-player-test\.apk/);
    assert.match(patchedBody.body, /No detections/);
    assert.ok(requests.some((line) => line.startsWith('POST /api/v3/files')));
    assert.ok(requests.includes('PATCH /repos/RUST-PLAYER/RUST-PLAYER/releases/42'));
  } finally {
    server.close();
    fs.rmSync(dir, { recursive: true, force: true });
  }
});
