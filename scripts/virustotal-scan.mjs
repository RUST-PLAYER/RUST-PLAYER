#!/usr/bin/env node
import { createHash } from 'node:crypto';
import { createReadStream, createWriteStream } from 'node:fs';
import { appendFile, mkdtemp, readFile, rm, stat } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { basename, join } from 'node:path';
import { Readable } from 'node:stream';
import { pipeline } from 'node:stream/promises';

const VT_BASE = (process.env.VIRUSTOTAL_API_BASE || 'https://www.virustotal.com/api/v3').replace(/\/$/, '');
const GH_BASE = (process.env.GITHUB_API_BASE || 'https://api.github.com').replace(/\/$/, '');
const VT_KEY = process.env.VIRUSTOTAL_API_KEY || '';
const GH_TOKEN = process.env.GITHUB_TOKEN || '';
const REPO = process.env.GITHUB_REPOSITORY || 'RUST-PLAYER/RUST-PLAYER';
const TAG = process.env.RELEASE_TAG || '';
const ALLOWED_UPLOAD_BYTES = 650 * 1024 * 1024;
const SMALL_UPLOAD_BYTES = 32 * 1024 * 1024;
const REPORT_START = '<!-- virustotal-report:start -->';
const REPORT_END = '<!-- virustotal-report:end -->';

const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

const recentVtRequests = [];
async function paceVtRequest() {
  for (;;) {
    const now = Date.now();
    while (recentVtRequests.length && now - recentVtRequests[0] > 60_000) {
      recentVtRequests.shift();
    }
    if (recentVtRequests.length < 4) {
      recentVtRequests.push(now);
      return;
    }
    const waitMs = 60_000 - (now - recentVtRequests[0]) + 250;
    await sleep(Math.max(waitMs, 1000));
  }
}

async function fetchWithRetry(url, options, { attempts = 6, vt = false } = {}) {
  for (let attempt = 1; attempt <= attempts; attempt += 1) {
    if (vt) await paceVtRequest();
    const response = await fetch(url, options);
    const retryable = vt ? [429, 500, 502, 503, 504].includes(response.status) : [502, 503, 504].includes(response.status);
    if (!retryable || attempt === attempts) return response;
    const retryAfter = Number(response.headers.get('retry-after'));
    const waitMs = Number.isFinite(retryAfter) && retryAfter > 0
      ? Math.min(retryAfter * 1000, 120_000)
      : Math.min(5000 * attempt, 30_000);
    await response.arrayBuffer().catch(() => {});
    await sleep(waitMs);
  }
  throw new Error('request retry loop exhausted');
}

function vtHeaders(extra = {}) {
  return {
    accept: 'application/json',
    'x-apikey': VT_KEY,
    ...extra
  };
}

function ghHeaders(extra = {}) {
  return {
    accept: 'application/vnd.github+json',
    authorization: `Bearer ${GH_TOKEN}`,
    'x-github-api-version': '2022-11-28',
    'user-agent': 'rust-player-virustotal-scan',
    ...extra
  };
}

async function vtRequest(urlOrPath, options = {}) {
  const url = urlOrPath.startsWith('http') ? urlOrPath : `${VT_BASE}${urlOrPath}`;
  const response = await fetchWithRetry(url, {
    ...options,
    headers: vtHeaders(options.headers || {})
  }, { vt: true });
  if (response.status === 404) {
    await response.arrayBuffer().catch(() => {});
    return null;
  }
  if (!response.ok) {
    const detail = (await response.text().catch(() => '')).slice(0, 300);
    throw new Error(`VirusTotal request failed with HTTP ${response.status}${detail ? `: ${detail}` : ''}`);
  }
  return response;
}

function statsFromReport(report) {
  const stats = report?.data?.attributes?.last_analysis_stats
    || report?.data?.attributes?.stats;
  if (!stats || typeof stats !== 'object') return null;
  const normalized = {};
  for (const key of ['malicious', 'suspicious', 'undetected', 'harmless', 'timeout', 'failure']) {
    normalized[key] = Number(stats[key] || 0);
  }
  return normalized;
}

function summarizeStats(stats) {
  if (!stats) return { status: 'unknown', label: 'No report', stats: null };
  const total = stats.malicious + stats.suspicious + stats.undetected + stats.harmless + stats.timeout + stats.failure;
  if (stats.malicious > 0) {
    return { status: 'malicious', label: `${stats.malicious} malicious / ${total} engines`, stats };
  }
  if (stats.suspicious > 0) {
    return { status: 'suspicious', label: `${stats.suspicious} suspicious / ${total} engines`, stats };
  }
  if (total === 0) {
    return { status: 'unknown', label: 'No engines reported', stats };
  }
  return {
    status: 'clean',
    label: `No detections (${stats.undetected + stats.harmless}/${total})`,
    stats
  };
}

async function sha256File(path) {
  const hash = createHash('sha256');
  for await (const chunk of createReadStream(path)) {
    hash.update(chunk);
  }
  return hash.digest('hex');
}

function safeFileName(asset, index) {
  const cleaned = basename(asset.name || `asset-${index}`).replace(/[^A-Za-z0-9._-]/g, '_');
  return `${index}-${cleaned || 'asset'}`;
}

async function downloadAsset(asset, destination) {
  const downloadUrl = asset.browser_download_url || asset.url;
  if (!downloadUrl) throw new Error('GitHub asset has no download URL');
  const headers = { 'user-agent': 'rust-player-virustotal-scan' };
  if (downloadUrl.startsWith(`${GH_BASE}/`)) {
    headers.authorization = `Bearer ${GH_TOKEN}`;
    headers.accept = 'application/octet-stream';
  }
  const response = await fetchWithRetry(downloadUrl, { headers, redirect: 'follow' });
  if (!response.ok) throw new Error(`asset download failed with HTTP ${response.status}`);
  await pipeline(Readable.fromWeb(response.body), createWriteStream(destination));
}

async function waitForAnalysis(analysisId) {
  for (let attempt = 0; attempt < 60; attempt += 1) {
    const response = await vtRequest(`/analyses/${encodeURIComponent(analysisId)}`);
    if (!response) throw new Error('VirusTotal analysis report was not found');
    const body = await response.json();
    const attributes = body?.data?.attributes || {};
    if (attributes.status === 'completed') {
      return attributes.stats || null;
    }
    await sleep(15_000);
  }
  throw new Error('VirusTotal analysis timed out');
}

async function uploadFileForAnalysis(filePath, assetName, size) {
  if (size > ALLOWED_UPLOAD_BYTES) {
    throw new Error(`file exceeds the ${Math.round(ALLOWED_UPLOAD_BYTES / (1024 * 1024))} MiB VirusTotal upload limit`);
  }
  let uploadUrl = `${VT_BASE}/files`;
  if (size > SMALL_UPLOAD_BYTES) {
    const uploadUrlResponse = await vtRequest('/files/upload_url');
    const uploadUrlBody = await uploadUrlResponse.json();
    if (typeof uploadUrlBody?.data !== 'string') {
      throw new Error('VirusTotal did not return a large-file upload URL');
    }
    uploadUrl = uploadUrlBody.data;
  }
  const bytes = await readFile(filePath);
  const form = new FormData();
  form.append('file', new Blob([bytes]), assetName);
  const response = await vtRequest(uploadUrl, { method: 'POST', body: form });
  const body = await response.json();
  const analysisId = body?.data?.id;
  if (!analysisId) throw new Error('VirusTotal upload did not return an analysis id');
  return waitForAnalysis(analysisId);
}

async function scanAsset(asset, index, workDir) {
  const bytes = Number(asset.size || 0);
  let filePath = null;
  let hash = null;
  const digestMatch = /^sha256:([0-9a-f]{64})$/i.exec(asset.digest || '');
  if (digestMatch) hash = digestMatch[1].toLowerCase();

  async function ensureDownloaded() {
    if (filePath) return filePath;
    filePath = join(workDir, safeFileName(asset, index));
    await downloadAsset(asset, filePath);
    const actual = await sha256File(filePath);
    if (hash && hash !== actual) {
      throw new Error(`downloaded asset SHA-256 mismatch (expected ${hash}, got ${actual})`);
    }
    hash = actual;
    return filePath;
  }

  try {
    if (!hash) await ensureDownloaded();
    const existing = await vtRequest(`/files/${hash}`);
    let stats;
    if (existing) {
      stats = statsFromReport(await existing.json());
    } else {
      const uploadedPath = await ensureDownloaded();
      const actualSize = bytes || (await stat(uploadedPath)).size;
      stats = await uploadFileForAnalysis(uploadedPath, asset.name, actualSize);
    }
    const summary = summarizeStats(stats);
    return {
      name: asset.name,
      hash,
      status: summary.status,
      label: summary.label,
      stats: summary.stats
    };
  } catch (error) {
    return {
      name: asset.name,
      hash: hash || 'unknown',
      status: 'error',
      label: `Scan failed: ${error.message}`,
      stats: null
    };
  }
}

function markdownEscape(value) {
  return String(value).replace(/\|/g, '\\|').replace(/\r?\n/g, ' ');
}

function buildReport(results, scannedAt) {
  const lines = [
    REPORT_START,
    '## VirusTotal scan results',
    '',
    `Scanned at ${scannedAt}. Results are provided by the [VirusTotal](https://www.virustotal.com/) public API and reflect its current engine detections. No detections is not a guarantee that a file is safe.`,
    '',
    '| Asset | VirusTotal result | Report |',
    '| --- | --- | --- |'
  ];
  for (const result of results) {
    const link = result.hash && result.hash !== 'unknown'
      ? `[View on VirusTotal](https://www.virustotal.com/gui/file/${result.hash})`
      : 'Unavailable';
    lines.push(`| \`${markdownEscape(result.name)}\` | ${markdownEscape(result.label)} | ${link} |`);
  }
  lines.push('', REPORT_END);
  return lines.join('\n');
}

function replaceReportSection(body, section) {
  let cleaned = body || '';
  const start = cleaned.indexOf(REPORT_START);
  if (start !== -1) {
    const end = cleaned.indexOf(REPORT_END, start);
    if (end !== -1) {
      cleaned = `${cleaned.slice(0, start)}${cleaned.slice(end + REPORT_END.length)}`;
    }
  }
  cleaned = cleaned.trimEnd();
  return cleaned ? `${cleaned}\n\n${section}\n` : `${section}\n`;
}

async function writeSummary(markdown) {
  if (process.env.GITHUB_STEP_SUMMARY) {
    await appendFile(process.env.GITHUB_STEP_SUMMARY, `${markdown}\n`, 'utf8');
  }
  console.log(markdown);
}

async function main() {
  if (!VT_KEY) {
    const message = 'VirusTotal scanning skipped: add the `VIRUSTOTAL_API_KEY` repository secret to enable release artifact scans.';
    await writeSummary(message);
    return;
  }
  if (!TAG) throw new Error('RELEASE_TAG is required');
  if (!GH_TOKEN) throw new Error('GITHUB_TOKEN is required to update the GitHub release');

  const releaseResponse = await fetchWithRetry(
    `${GH_BASE}/repos/${REPO}/releases/tags/${encodeURIComponent(TAG)}`,
    { headers: ghHeaders() }
  );
  if (!releaseResponse.ok) {
    throw new Error(`could not load release ${TAG}: HTTP ${releaseResponse.status}`);
  }
  const release = await releaseResponse.json();
  const assets = Array.isArray(release.assets) ? release.assets : [];
  if (!assets.length) {
    await writeSummary(`Release ${TAG} has no assets to scan.`);
    return;
  }

  const workDir = await mkdtemp(join(tmpdir(), 'rust-player-vt-'));
  let results;
  try {
    results = [];
    for (let index = 0; index < assets.length; index += 1) {
      const asset = assets[index];
      console.log(`Scanning ${asset.name}...`);
      results.push(await scanAsset(asset, index, workDir));
    }
  } finally {
    await rm(workDir, { recursive: true, force: true });
  }

  const scannedAt = new Date().toISOString().replace('T', ' ').replace(/\.\d+Z$/, ' UTC');
  const section = buildReport(results, scannedAt);
  const updatedBody = replaceReportSection(release.body, section);
  const patchResponse = await fetchWithRetry(
    `${GH_BASE}/repos/${REPO}/releases/${release.id}`,
    {
      method: 'PATCH',
      headers: ghHeaders({ 'content-type': 'application/json' }),
      body: JSON.stringify({ body: updatedBody })
    }
  );
  if (!patchResponse.ok) {
    throw new Error(`could not update release ${TAG}: HTTP ${patchResponse.status}`);
  }

  await writeSummary(section);
  const flagged = results.filter((result) => result.status === 'malicious' || result.status === 'suspicious');
  if (flagged.length) {
    console.log(`::warning::VirusTotal reported detections for ${flagged.length} release asset(s). Review the release notes before distributing.`);
  }
  if (results.some((result) => result.status === 'error')) {
    throw new Error('one or more VirusTotal scans failed; see the release report');
  }
}

main().catch((error) => {
  console.error(error.message);
  process.exitCode = 1;
});
