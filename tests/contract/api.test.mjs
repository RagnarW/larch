// Contract tests for the HTTP API: /api/status, /api/refresh,
// /api/autorefresh, /api/events, the methods that each path takes, 403 for a foreign Host or Origin, a new file that the
// git config hides, and the snapshot command that finds the server through its server file (also right after a switch). /api/timeline, /api/snapshot and /api/proposal have more tests in live.test.mjs and
// server.test.mjs; the stale event is in stack.test.mjs. Black-box: the binary (LARCH_BIN) and HTTP.
import { test, before, after } from 'node:test';
import assert from 'node:assert/strict';
import { existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync } from 'node:fs';
import { connect } from 'node:net';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { TOOL_DIR, build, cg, git, javaFile, write } from '../scenarios/build.mjs';
import { startServer } from '../scenarios/server.mjs';

let root, repo, s;
before(async () => {
  root = mkdtempSync(join(tmpdir(), 'cg-api-'));
  repo = build(join(root, 'repos'), ['worktree:api'])['worktree:api'];
  // A long quiet period: no snapshot is kept on its own while the test runs.
  s = await startServer(repo, { cache: join(root, 'cache'), quietMs: 600_000 });
});
after(async () => {
  await s?.stop();
  // The server starts git's file system monitor for the repository (see the test at the end). Stop it with the test.
  try { git(repo, 'fsmonitor--daemon', 'stop'); } catch { /* it did not run */ }
  rmSync(root, { recursive: true, force: true });
});

const kinds = t => t.positions.map(p => p.kind).join(',');

/** Sends a raw request to the server on port. Returns the status. */
const raw = (port, request) => new Promise((resolve, reject) => {
  const socket = connect(port, '127.0.0.1');
  let answer = '';
  socket.on('connect', () => socket.write(request));
  socket.on('data', d => { answer += d; });
  socket.on('end', () => resolve(+answer.split(' ')[1]));
  socket.on('error', reject);
});

test('/api/status has the key, the flags, the sync state and the tick count', async () => {
  const status = await s.status();
  for (const [field, type] of Object.entries({ key: 'object', autoRefresh: 'boolean', stale: 'boolean',
    indexing: 'boolean', lastCheck: 'string', sync: 'object', quietSeconds: 'number', ticks: 'number' })) {
    assert.equal(typeof status[field], type, field);
  }
  assert.equal(status.autoRefresh, true);
  assert.equal(status.stale, false);
  assert.equal(status.sync.branch, 'feat/x');
  const t = await s.timeline();
  assert.deepEqual(status.key, t.key);
});

test('a request for another host name is 403, so a web page cannot reach the server through its own name', async () => {
  const port = new URL(s.url).port;
  const status = host => raw(port, `GET /api/status HTTP/1.1\r\nHost: ${host}\r\nConnection: close\r\n\r\n`);
  assert.equal(await status(`evil.example:${port}`), 403);
  assert.equal(await status(`localhost:${port}`), 200);
  assert.equal((await s.get('/api/status')).status, 200, 'fetch sends Host 127.0.0.1:PORT, which is allowed');
});

test('paths that change state take POST only, and /api/autorefresh takes only true or false', async () => {
  for (const path of ['/api/refresh', '/api/snapshot', '/api/autorefresh']) {
    const r = await s.get(path);
    assert.equal(r.status, 405, path);
  }
  assert.equal((await s.status()).autoRefresh, true, 'a GET does not change auto-refresh');
  const bad = await s.get('/api/autorefresh', { method: 'POST', body: 'maybe' });
  assert.equal(bad.status, 400);
  assert.equal((await s.status()).autoRefresh, true, 'a bad body does not change auto-refresh');

  // The refresh runs after the answer. Wait for its end, so that its events do not reach the next test.
  const stream = await s.events();
  try {
    const r = await s.get('/api/refresh', { method: 'POST' });
    assert.equal(r.status, 202);
    assert.equal((await r.json()).key.repo, (await s.status()).key.repo);
    await stream.next('updated', 'the update of the refresh');
    await stream.next('status', 'the status at the end of the refresh', x => !x.indexing);
  } finally {
    await stream.close();
  }
});

test('/api/events starts with the status, sends status on a toggle, and updated on a change', async () => {
  const stream = await s.events();
  try {
    const first = await stream.next('status', 'the first status');
    assert.equal(first.autoRefresh, true);

    // Each step drops the events before it, and waits for an event that only the step can cause.
    stream.clear();
    let r = await s.get('/api/autorefresh', { method: 'POST', body: 'false' });
    assert.equal((await r.json()).autoRefresh, false);
    await stream.next('status', 'the status after the toggle to false', x => x.autoRefresh === false);
    assert.equal((await s.status()).autoRefresh, false);
    stream.clear();
    r = await s.get('/api/autorefresh', { method: 'POST', body: 'true' });
    assert.equal((await r.json()).autoRefresh, true);
    await stream.next('status', 'the status after the toggle to true', x => x.autoRefresh === true);

    stream.clear();
    write(repo, ...javaFile('core', 'org.example.core.Journal', 'public class $ { Store store; }'));
    const key = await stream.next('updated', 'the update after an edit');
    // The event comes after the data: the timeline already has the new class.
    const t = await s.timeline();
    assert.deepEqual(key, t.key);
    assert.ok(t.types.some(x => x.fqn === 'org.example.core.Journal'), 'the new class is on the timeline');
  } finally {
    await stream.close();
  }
});

test('the snapshot command finds the server of the working tree and keeps a snapshot', async () => {
  assert.equal(kinds(await s.timeline()), 'base,local,live');
  const stream = await s.events();
  try {
    stream.clear();
    const r = cg(repo, 'snapshot');
    assert.equal(r.code, 0, r.err);
    assert.deepEqual(JSON.parse(r.out), { added: true });
    await stream.next('updated', 'the update after the snapshot');
    assert.equal(kinds(await s.timeline()), 'base,local,snapshot');
  } finally {
    await stream.close();
  }
});

test('a request from a page on another site is 403, also with a local Host', async () => {
  const port = new URL(s.url).port;
  const post = (path, origin, body = '') => raw(port, `POST ${path} HTTP/1.1\r\nHost: localhost:${port}\r\n`
    + `Origin: ${origin}\r\nContent-Length: ${body.length}\r\nConnection: close\r\n\r\n${body}`);
  assert.equal(await post('/api/refresh', 'http://evil.example'), 403);
  assert.equal(await post('/api/snapshot', 'null'), 403);
  assert.equal(await post('/api/autorefresh', 'http://localhost.evil.example', 'false'), 403);
  assert.equal((await s.status()).autoRefresh, true, 'the refused request changed nothing');
  assert.equal(await post('/api/autorefresh', `http://localhost:${port}`, 'true'), 200, 'the page of the server');
  // A page of another server on this machine, for example the dev server of a pull request, is another origin.
  assert.equal(await post('/api/autorefresh', `http://localhost:${+port === 3000 ? 3001 : 3000}`, 'false'), 403);
  assert.equal((await s.status()).autoRefresh, true, 'the refused request changed nothing');
  // A GET from an <img> or a <script> on another page has no Origin: the browser says where it comes from.
  const get = (path, site) => raw(port, `GET ${path} HTTP/1.1\r\nHost: localhost:${port}\r\n`
    + `Sec-Fetch-Site: ${site}\r\nConnection: close\r\n\r\n`);
  for (const site of ['cross-site', 'same-site']) {
    assert.equal(await get('/api/timeline', site), 403, site);
    assert.equal(await get('/%61pi/timeline', site), 403, `${site}, encoded`);
  }
  assert.equal(await get('/api/timeline', 'same-origin'), 200);
  assert.equal(await get('/api/timeline', 'none'), 200, 'typed in the address bar');
});

test('at most 32 event streams are open; a closed one makes room', async () => {
  const port = new URL(s.url).port;
  /** Opens an event stream. Resolves to its status and the socket, which stays open. */
  const open = () => new Promise((resolve, reject) => {
    const socket = connect(port, '127.0.0.1');
    let answer = '';
    socket.on('connect', () => socket.write(`GET /api/events HTTP/1.1\r\nHost: localhost:${port}\r\n\r\n`));
    socket.on('data', d => {
      answer += d;
      if (answer.includes('\r\n')) resolve({ status: +answer.split(' ')[1], socket });
    });
    socket.on('error', reject);
  });
  const streams = [];
  try {
    // Other tests and the test helper can hold streams too: open until the first 503.
    let last;
    while (streams.length <= 32 && (last = await open()).status === 200) streams.push(last);
    streams.push(last);
    assert.equal(last.status, 503, `refused after ${streams.length - 1} streams`);
    assert.ok(streams.length - 1 <= 32, 'at most 32');
    streams.shift().socket.destroy();
    // The server sees the closed stream at its next write: a keep-alive every 15 s, or the next status.
    assert.equal(await post(port, '/api/autorefresh', 'true'), 200);
    let again;
    for (let i = 0; i < 100 && again?.status !== 200; i++) {
      again?.socket.destroy();
      again = await open();
      if (again.status !== 200) await new Promise(r => setTimeout(r, 100));
    }
    streams.push(again);
    assert.equal(again.status, 200, 'a closed stream makes room');
  } finally {
    for (const x of streams) x.socket.destroy();
  }
});

/** A POST of body to path, from the page of the server. Returns the status. */
const post = (port, path, body) => raw(port, `POST ${path} HTTP/1.1\r\nHost: localhost:${port}\r\n`
  + `Origin: http://localhost:${port}\r\nContent-Length: ${body.length}\r\nConnection: close\r\n\r\n${body}`);

test('a new file shows also when the git config hides new files', async () => {
  git(repo, 'config', 'status.showUntrackedFiles', 'no');
  try {
    await s.ticks(2);
    write(repo, ...javaFile('core', 'org.example.core.Ledger', 'public class $ { Store store; }'));
    await s.until(async () => (await s.timeline()).types.some(x => x.fqn === 'org.example.core.Ledger'),
      'the new file on the timeline');
  } finally {
    git(repo, 'config', '--unset', 'status.showUntrackedFiles');
  }
});

test('a snapshot right after a branch switch belongs to the new branch', async () => {
  const other = build(join(root, 'repos'), ['worktree:switch'])['worktree:switch'];
  // No tick runs during the test: the snapshot request must see the switch itself.
  const server = await startServer(other, { cache: join(root, 'cache'), quietMs: 600_000, tickMs: 600_000 });
  try {
    assert.equal((await server.status()).sync.branch, 'feat/x');
    git(other, 'switch', '-q', 'dev'); // the files that are not committed stay
    const r = cg(other, 'snapshot');
    assert.equal(r.code, 0, r.err);
    assert.deepEqual(JSON.parse(r.out), { added: true });
    const t = await server.timeline();
    assert.equal(t.sync.branch, 'dev');
    assert.equal(kinds(t), 'base,snapshot');
    assert.equal(git(other, 'rev-parse', `${t.positions[1].sha}^`), git(other, 'rev-parse', 'dev'),
      'the parent of the snapshot is the head of dev');
  } finally {
    await server.stop();
  }
});

test('the working tree check uses the file system monitor and the untracked cache of git, and leaves the config alone', async t => {
  // Without them, `git status` scans the whole tree at each tick: 1 s on 21,000 files, 0.05 s with them.
  // Git without a built-in monitor for this platform (or older than 2.37) cannot run the daemon: nothing to check then.
  const probe = join(root, 'probe');
  mkdirSync(probe);
  git(probe, 'init', '-q');
  try { git(probe, '-c', 'core.fsmonitor=true', 'status'); git(probe, 'fsmonitor--daemon', 'status'); }
  catch { return t.skip('git cannot run its file system monitor here'); }
  finally { try { git(probe, 'fsmonitor--daemon', 'stop'); } catch { /* it did not run */ } }
  await s.status();
  assert.doesNotThrow(() => git(repo, 'fsmonitor--daemon', 'status'), 'the daemon runs for the working tree');
  // The private index of the tool keeps both extensions: FSMN (the monitor token) and UNTR (the untracked cache).
  const cache = join(root, 'cache');
  const indexes = [join(repo, '.git', TOOL_DIR.slice(1), 'worktree', 'index'),
    ...readdirSync(cache).map(d => join(cache, d, 'worktree', 'index'))].filter(existsSync);
  assert.ok(indexes.length > 0, 'the tool has a private index');
  const has = tag => indexes.some(f => readFileSync(f).toString('latin1').includes(tag));
  assert.ok(has('FSMN'), 'a private index has the monitor token');
  assert.ok(has('UNTR'), 'a private index has the untracked cache');
  for (const key of ['core.fsmonitor', 'core.untrackedCache']) {
    assert.throws(() => git(repo, 'config', '--get', key), `${key} is not set in the config of the repository`);
  }
});
