// Starts `larch serve` on a scenario repository for a test, and stops it again. Black-box: it runs the binary
// (LARCH_BIN) and talks HTTP. Tests wait on /api/status and /api/timeline, never on fixed sleeps.
import { spawn, execFileSync } from 'node:child_process';
import { createServer } from 'node:net';
import { BIN, FAKE_GH, cacheEnv, gitEnv } from './build.mjs';

/** A free TCP port on 127.0.0.1. */
export function freePort() {
  return new Promise((resolve, reject) => {
    const s = createServer();
    s.once('error', reject);
    s.listen(0, '127.0.0.1', () => { const { port } = s.address(); s.close(() => resolve(port)); });
  });
}

/**
 * Starts serve. options: cwd (default repo; with noRepo, serve takes the current directory), port, quietMs (500),
 * tickMs (100), interval (the GitHub poll in seconds, 3600), cache (required: a folder of the test, see cacheEnv),
 * env (more variables), args (more args).
 * Resolves when the first build is done (/api/status answers with no `building`); with options.duringBuild, as soon
 * as /api/status answers.
 */
export async function startServer(repo, options = {}) {
  const port = options.port ?? await freePort();
  if (!options.cache) throw new Error('startServer needs options.cache');
  const args = ['serve', ...(options.noRepo ? [] : ['--repo', repo]), '--port', String(port), '--no-open',
    '--interval', String(options.interval ?? 3600), '--quiet-ms', String(options.quietMs ?? 500), '--tick-ms', String(options.tickMs ?? 100),
    ...(options.args ?? [])];
  const env = gitEnv({ PATH: `${FAKE_GH}:${process.env.PATH}`, ...cacheEnv(options.cache), ...options.env });
  const proc = spawn(BIN, args, { cwd: options.cwd ?? repo, env, detached: true, stdio: ['ignore', 'pipe', 'pipe'] });
  let log = '';
  proc.stdout.on('data', d => { log += d; });
  proc.stderr.on('data', d => { log += d; });
  const url = `http://127.0.0.1:${port}`;
  const server = {
    port, url, proc, repo,
    log: () => log,
    async get(path, init) { return fetch(url + path, init); },
    async json(path) {
      const r = await fetch(url + path, { cache: 'no-store' });
      if (!r.ok) throw new Error(`${path}: ${r.status} ${await r.text()}`);
      return r.json();
    },
    status() { return server.json('/api/status'); },
    timeline() { return server.json('/api/timeline'); },
    /** Polls fn (async, returns a truthy value when done) until it is done; fails after timeoutMs with the server log. */
    async until(fn, what, timeoutMs = 30_000) {
      const end = Date.now() + timeoutMs;
      let last;
      while (Date.now() < end) {
        try {
          const v = await fn();
          if (v) return v;
        } catch (e) {
          last = e;
        }
        await new Promise(r => setTimeout(r, 50));
      }
      throw new Error(`timed out waiting for ${what}${last ? ` (${last.message})` : ''}\n--- server log ---\n${log}`);
    },
    /**
     * Opens /api/events. next(name, what, match) resolves with the data (parsed JSON) of the next event with that name
     * (and for which match(data) is true; it drops the events before it). clear() drops the events received so far, so
     * the next next() waits for an event after the call.
     */
    async events() {
      const abort = new AbortController();
      const response = await fetch(url + '/api/events', { signal: abort.signal });
      if (response.headers.get('content-type') !== 'text/event-stream') {
        throw new Error(`/api/events: content type ${response.headers.get('content-type')}`);
      }
      const reader = response.body.getReader();
      const decoder = new TextDecoder();
      let buffer = '';
      const queue = [];
      const pump = (async () => {
        try {
          for (;;) {
            const { value, done } = await reader.read();
            if (done) return;
            buffer += decoder.decode(value, { stream: true });
            let end;
            while ((end = buffer.indexOf('\n\n')) >= 0) {
              const block = buffer.slice(0, end);
              buffer = buffer.slice(end + 2);
              const name = block.match(/^event: (.*)$/m)?.[1];
              const data = block.match(/^data: (.*)$/m)?.[1];
              if (name) queue.push({ name, data: JSON.parse(data) });
            }
          }
        } catch { /* aborted */ }
      })();
      return {
        next(name, what, match = () => true) {
          return server.until(async () => {
            const i = queue.findIndex(e => e.name === name && match(e.data));
            return i >= 0 && queue.splice(0, i + 1)[i].data;
          }, what ?? `the event ${name}`);
        },
        clear() { queue.length = 0; },
        async close() {
          abort.abort();
          await pump;
        },
      };
    },
    /** Waits until the server has done n more work-tree checks than now. */
    async ticks(n = 2) {
      const start = (await server.status()).ticks;
      await server.until(async () => (await server.status()).ticks >= start + n, `${n} ticks`);
    },
    /** Stops the server process group and the fsmonitor daemon of the repo. */
    async stop() {
      if (proc.exitCode === null) {
        try { process.kill(-proc.pid, 'SIGTERM'); } catch { /* already gone */ }
        await new Promise(r => { proc.once('exit', r); setTimeout(r, 5000); });
        // A server that does not end on SIGTERM would keep the pipes of the test open, and the test run with them.
        if (proc.exitCode === null) { try { process.kill(-proc.pid, 'SIGKILL'); } catch { /* gone just now */ } }
      }
      try {
        execFileSync('git', ['-C', repo, 'fsmonitor--daemon', 'stop'], { env: gitEnv(), stdio: 'ignore', timeout: 15_000 });
      } catch { /* no daemon */ }
    },
  };
  const exited = new Promise(resolve => proc.once('exit', code => resolve(code)));
  await Promise.race([
    server.until(async () => {
      const r = await fetch(url + '/api/status');
      return r.ok && (options.duringBuild || !(await r.json()).building);
    }, 'the first build', 90_000),
    exited.then(code => { throw new Error(`serve exited with ${code}\n${log}`); }),
  ]);
  return server;
}
