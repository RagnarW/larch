// Contract test for `serve --timeline FILE`: a stored timeline and
// the UI, with no git, no indexing and no live mode. The server runs in an empty folder, so the UI must come from the
// binary itself. Black-box: the binary (LARCH_BIN) and HTTP.
import { test, before, after } from 'node:test';
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { connect } from 'node:net';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { BIN, cacheEnv, gitEnv } from '../scenarios/build.mjs';
import { freePort } from '../scenarios/server.mjs';

const HOME = resolve(dirname(fileURLToPath(import.meta.url)), '../..');
const TIMELINE = join(HOME, 'tests/timeline/shop.timeline.json');

let root, proc, url, log = '';
before(async () => {
  root = mkdtempSync(join(tmpdir(), 'cg-serve-timeline-'));
  const port = await freePort();
  proc = spawn(BIN, ['serve', '--timeline', TIMELINE, '--port', String(port), '--no-open'], {
    cwd: root, env: gitEnv({ ...cacheEnv(join(root, 'cache')) }), detached: true,
    stdio: ['ignore', 'pipe', 'pipe'] });
  proc.stdout.on('data', d => { log += d; });
  proc.stderr.on('data', d => { log += d; });
  url = `http://127.0.0.1:${port}`;
  for (let i = 0; ; i++) {
    try {
      if ((await fetch(url + '/api/timeline')).ok) break;
    } catch { /* not up yet */ }
    if (proc.exitCode !== null || i > 600) throw new Error(`serve did not start\n${log}`);
    await new Promise(r => setTimeout(r, 100));
  }
});
after(async () => {
  if (proc?.exitCode === null) {
    try { process.kill(-proc.pid, 'SIGTERM'); } catch { /* already gone */ }
    await new Promise(r => { proc.once('exit', r); setTimeout(r, 5000); });
  }
  rmSync(root, { recursive: true, force: true });
});

/**
 * Sends one raw request, so that the path and the Host header reach the server as written (fetch removes `..` and sets
 * Host itself). Returns the status.
 */
function rawStatus(path, { method = 'GET', host = 'localhost' } = {}) {
  return new Promise((resolvePromise, reject) => {
    const socket = connect(new URL(url).port, '127.0.0.1');
    let answer = '';
    socket.on('connect', () => socket.write(`${method} ${path} HTTP/1.1\r\nHost: ${host}\r\nConnection: close\r\n\r\n`));
    socket.on('data', d => { answer += d; });
    socket.on('end', () => resolvePromise(+answer.split(' ')[1]));
    socket.on('error', reject);
  });
}

test('/api/timeline answers the stored timeline', async () => {
  const r = await fetch(url + '/api/timeline');
  assert.equal(r.status, 200);
  assert.match(r.headers.get('content-type'), /^application\/json/);
  assert.equal(r.headers.get('content-length'), String(readFileSync(TIMELINE).length), 'the length, not chunks');
  assert.deepEqual(await r.json(), JSON.parse(readFileSync(TIMELINE, 'utf8')));
});

test('/ answers the UI page, which the browser must always check again', async () => {
  const r = await fetch(url + '/');
  assert.equal(r.status, 200);
  assert.match(r.headers.get('content-type'), /^text\/html/);
  assert.equal(r.headers.get('cache-control'), 'no-cache');
  const html = await r.text();
  assert.match(html, /<svg id="canvas"/);
  const index = await fetch(url + '/index.html');
  assert.equal(index.status, 200);
  assert.equal(await index.text(), html);
});

test('the scripts and styles of the page come with their types, and assets are cached for good', async () => {
  const html = await (await fetch(url + '/')).text();
  const links = [...html.matchAll(/(?:src|href)="\/?(assets\/[^"]+)"/g)].map(m => m[1]);
  assert.ok(links.some(l => l.endsWith('.js')), 'the page loads a script from assets/');
  for (const link of links) {
    const r = await fetch(url + '/' + link);
    assert.equal(r.status, 200, link);
    const type = link.endsWith('.js') ? /^text\/javascript/ : link.endsWith('.css') ? /^text\/css/ : /./;
    assert.match(r.headers.get('content-type'), type, link);
    assert.equal(r.headers.get('cache-control'), 'public, max-age=31536000, immutable', link);
    assert.ok((await r.arrayBuffer()).byteLength > 0, link);
  }
});

test('a file that does not exist is 404, and a path with .. is 400', async () => {
  assert.equal((await fetch(url + '/nope.js')).status, 404);
  assert.equal((await fetch(url + '/assets/nope.js')).status, 404);
  assert.equal(await rawStatus('/assets/../../etc/passwd'), 400);
  assert.equal(await rawStatus('/..%2f..%2fetc/passwd'), 400);
  assert.equal(await rawStatus('/%2e%2e/%2e%2e/etc/passwd'), 400);
});

test('only GET and HEAD are answered', async () => {
  assert.equal((await fetch(url + '/', { method: 'HEAD' })).status, 200);
  assert.equal((await fetch(url + '/api/timeline', { method: 'HEAD' })).status, 200);
  for (const [method, path] of [['POST', '/api/timeline'], ['DELETE', '/index.html'], ['PUT', '/']]) {
    assert.equal(await rawStatus(path, { method }), 405, `${method} ${path}`);
  }
});

test('a request for another host name is 403, so a web page cannot reach the server through its own name', async () => {
  const port = new URL(url).port;
  for (const host of ['evil.example', `evil.example:${port}`, `127.0.0.1.evil.example:${port}`]) {
    assert.equal(await rawStatus('/api/timeline', { host }), 403, host);
  }
  for (const host of ['localhost', `localhost:${port}`, `127.0.0.1:${port}`, `[::1]:${port}`]) {
    assert.equal(await rawStatus('/api/timeline', { host }), 200, host);
  }
});

test('a stored timeline has no live API', async () => {
  // The page asks /api/status first: 404 tells it that no live updates come.
  for (const path of ['/api/status', '/api/events', '/api/proposal?name=plan']) {
    assert.equal((await fetch(url + path)).status, 404, path);
  }
  for (const path of ['/api/refresh', '/api/snapshot', '/api/autorefresh']) {
    assert.equal((await fetch(url + path, { method: 'POST', body: 'true' })).status, 405, path);
  }
});
