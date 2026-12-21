// Builds small git repositories for the scenario tests. Black-box: it calls only git and
// the larch binary (LARCH_BIN, default target/release/larch).
//
// Each scenario is a clone of a bare origin at <root>/github.com/test/<name>.git: the slug comes from the text
// "github.com" in the origin URL, so no network and no URL mapping are needed. Names, emails and dates are fixed, so
// the commit SHAs are the same on every run.
//
// Use: node tests/scenarios/build.mjs <root> [name ...]   (no names: all scenarios)
import { execFileSync, spawnSync } from 'node:child_process';
import { mkdirSync, writeFileSync, rmSync, existsSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const HOME = resolve(dirname(fileURLToPath(import.meta.url)), '../..');
export const BIN = process.env.LARCH_BIN ?? join(HOME, 'target/release/larch');
export const FAKE_GH = join(HOME, 'tests/scenarios/fake-gh');

/** The environment for git and the binary: no user or system git config, fixed author and committer. */
export function gitEnv(extra = {}) {
  // No GIT_* variables of the caller (GIT_DIR, GIT_INDEX_FILE, ... from a git hook): they would point git elsewhere.
  const env = Object.fromEntries(Object.entries(process.env).filter(([k]) => !k.startsWith('GIT_')));
  return {
    ...env,
    GIT_CONFIG_GLOBAL: '/dev/null', GIT_CONFIG_NOSYSTEM: '1',
    GIT_AUTHOR_NAME: 'Test', GIT_AUTHOR_EMAIL: 'test@example.com',
    GIT_COMMITTER_NAME: 'Test', GIT_COMMITTER_EMAIL: 'test@example.com',
    ...extra,
  };
}

/** No call to git or to the binary may block a test for longer than this: it fails with an error instead of hanging. */
const LIMIT_MS = 120_000;
let clock = 0;
/** Runs git in dir. A commit gets the next fixed date, so SHAs repeat between runs. */
export function git(dir, ...args) {
  const date = `2026-01-01T00:${String(clock).padStart(2, '0')}:00Z`;
  if (args[0] === 'commit') clock++;
  return execFileSync('git', ['-C', dir, ...args], {
    env: gitEnv({ GIT_AUTHOR_DATE: date, GIT_COMMITTER_DATE: date }), encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'], timeout: LIMIT_MS,
  }).trim();
}

/** The folder of Larch in a working tree, for its flows and proposals. */
export const TOOL_DIR = '.larch';

/** The cache and state variables for the binary: they point at folders of the test, so no test writes to the cache or
 * the list of servers of the user. */
export function cacheEnv(folder) {
  return { LARCH_CACHE: folder, LARCH_STATE: `${folder}-state` };
}

/** Runs the larch binary in dir, with the cache in the folder next to dir. Returns { code, out, err }. */
export function cg(dir, ...args) {
  const env = gitEnv({ ...cacheEnv(join(dirname(dir), '.cache')) });
  const r = spawnSync(BIN, args, { cwd: dir, env, encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'], timeout: LIMIT_MS });
  if (r.error) throw r.error;
  return { code: r.status ?? 1, out: r.stdout, err: r.stderr };
}

/** The path of a file in a corpus case: a path without a `src/` folder goes in module `m` as main code. */
export function casePath(path) {
  return path.startsWith('src/') || path.includes('/src/') ? path : `m/src/main/java/${path}`;
}

export function write(dir, path, text) {
  mkdirSync(dirname(join(dir, path)), { recursive: true });
  writeFileSync(join(dir, path), text);
}

/** A Java class in a Maven module: <module>/src/main/java/<package path>/<Name>.java. */
export function javaFile(module, fqn, body, test = false) {
  const i = fqn.lastIndexOf('.');
  const pkg = fqn.slice(0, i), name = fqn.slice(i + 1);
  return [`${module}/src/${test ? 'test' : 'main'}/java/${pkg.replaceAll('.', '/')}/${name}.java`,
    `package ${pkg};\n\n${body.replace('$', name)}\n`];
}

/** The base code: two modules, a few classes and edges. */
const BASE = [
  javaFile('core', 'org.example.core.Store', 'public class $ { Reader reader; Writer writer; }'),
  javaFile('core', 'org.example.core.Reader', 'public class $ { Store store; }'),
  javaFile('core', 'org.example.core.Writer', 'public class $ { }'),
  javaFile('core', 'org.example.core.StoreTest', 'public class $ { Store store; }', true),
  javaFile('app', 'org.example.app.App', 'public class $ { Service service; }'),
  javaFile('app', 'org.example.app.Service', 'public class $ { org.example.core.Store store; }'),
];

/** A flow over the base classes (format: docs/flows/FORMAT.md). checkedAt is filled in. */
function flowJson(checkedAt) {
  const step = (id, number, title, lane, fqn) => ({ id, number, title, lane, kind: 'step', description: title + '.',
    anchors: [{ fqn, role: 'primary' }] });
  return JSON.stringify({
    id: 'read-path', title: 'Read path', checkedAt,
    paths: [{ id: 'main', label: 'Main', default: true }],
    lanes: [{ id: 'app', name: 'App', kind: 'layer' }, { id: 'core', name: 'Core', kind: 'layer' }],
    steps: [step('call', 1, 'App calls the service', 'app', 'org.example.app.Service'),
      step('read', 2, 'The store reads', 'core', 'org.example.core.Reader')],
    handoffs: [{ from: 'call', to: 'read', kind: 'direct', carries: 'a key' }],
  }, null, 2);
}

/** A proposal version file (format: docs/proposals/FORMAT.md). */
function proposalJson(title, base, branch, items) {
  return JSON.stringify({ title, base, branch, summary: title + '.', items }, null, 2);
}

/**
 * Makes the origin and the clone, with the base commit on dev. Returns the clone directory. The facts cache is keyed by
 * the folder name, so scenario folder names are unique; tests set LARCH_CACHE to a folder of their own.
 */
function baseRepo(root, name) {
  clock = 0; // each scenario has the same dates, whatever was built before it
  const origin = join(root, 'github.com/test', name + '.git');
  const work = join(root, name);
  rmSync(origin, { recursive: true, force: true });
  rmSync(work, { recursive: true, force: true });
  const seed = join(root, '.seed-' + name);
  rmSync(seed, { recursive: true, force: true });
  mkdirSync(seed, { recursive: true });
  git(seed, 'init', '-q', '-b', 'dev');
  for (const [path, text] of BASE) write(seed, path, text);
  git(seed, 'add', '.');
  git(seed, 'commit', '-q', '-m', 'Base code');
  mkdirSync(dirname(origin), { recursive: true });
  execFileSync('git', ['clone', '-q', '--bare', seed, origin], { env: gitEnv(), timeout: LIMIT_MS });
  execFileSync('git', ['clone', '-q', origin, work], { env: gitEnv(), timeout: LIMIT_MS });
  rmSync(seed, { recursive: true, force: true });
  return work;
}

/** The scenarios by name. Each builds its repo in folder dir under root and returns the clone directory. */
export const SCENARIOS = {
  /** dev equal to origin/dev: no changes at all (the empty timeline). */
  clean: (root, dir) => baseRepo(root, dir),

  /** A new branch with no commits yet. */
  'new-branch': (root, dir) => {
    const work = baseRepo(root, dir);
    git(work, 'switch', '-q', '-c', 'feat/x');
    return work;
  },

  /** Two local commits that are not pushed: a new class, then a new edge. */
  'local-commits': (root, dir) => {
    const work = baseRepo(root, dir);
    git(work, 'switch', '-q', '-c', 'feat/x');
    write(work, ...javaFile('core', 'org.example.core.Cache', 'public class $ { Store store; }'));
    git(work, 'add', '.');
    git(work, 'commit', '-q', '-m', 'Add a cache');
    write(work, ...javaFile('app', 'org.example.app.Service', 'public class $ { org.example.core.Store store; org.example.core.Cache cache; }'));
    git(work, 'commit', '-q', '-am', 'The service uses the cache');
    return work;
  },

  /** One local commit, then a changed file and a new file that are not committed. */
  worktree: (root, dir) => {
    const work = baseRepo(root, dir);
    git(work, 'switch', '-q', '-c', 'feat/x');
    write(work, ...javaFile('core', 'org.example.core.Cache', 'public class $ { Store store; }'));
    git(work, 'add', '.');
    git(work, 'commit', '-q', '-m', 'Add a cache');
    write(work, ...javaFile('core', 'org.example.core.Writer', 'public class $ { Cache cache; }'));
    write(work, ...javaFile('core', 'org.example.core.Index', 'public class $ { Store store; }'));
    return work;
  },

  /**
   * A flow file on a clean dev, for the Flow tab and the start from a subfolder. Larch reads flows from .larch/flows.
   */
  flow: (root, dir) => {
    const work = baseRepo(root, dir);
    write(work, `${TOOL_DIR}/flows/read-path.json`, flowJson(git(work, 'rev-parse', 'HEAD')));
    return work;
  },

  /**
   * A stack of PRs on origin: feat/a on dev, feat/b on feat/a, and feat/c and feat/s on feat/b. The clone has feat/b
   * checked out and has never fetched feat/c or feat/s, so an index must fetch them. The open PRs: stackPrs().
   */
  stack: (root, dir) => {
    const work = baseRepo(root, dir);
    const change = (repo, branch, from, fqn, body, message) => {
      git(repo, 'switch', '-q', '-c', branch, from);
      write(repo, ...javaFile(fqn.includes('.app.') ? 'app' : 'core', fqn, body));
      git(repo, 'add', '.');
      git(repo, 'commit', '-q', '-m', message);
      git(repo, 'push', '-q', 'origin', branch);
    };
    change(work, 'feat/a', 'dev', 'org.example.core.Cache', 'public class $ { Store store; }', 'Add a cache');
    change(work, 'feat/b', 'feat/a', 'org.example.app.Service',
      'public class $ { org.example.core.Store store; org.example.core.Cache cache; }', 'The service uses the cache');
    const other = join(root, `.other-${dir}`);
    rmSync(other, { recursive: true, force: true });
    execFileSync('git', ['clone', '-q', join(root, 'github.com/test', dir + '.git'), other], { env: gitEnv(), timeout: LIMIT_MS });
    change(other, 'feat/c', 'origin/feat/b', 'org.example.core.Index', 'public class $ { Store store; Cache cache; }',
      'Index the store');
    change(other, 'feat/s', 'origin/feat/b', 'org.example.core.Stats', 'public class $ { Cache cache; }', 'Count hits');
    rmSync(other, { recursive: true, force: true });
    return work;
  },

  /**
   * Three proposals on branch feat/p: p is for feat/p (bound), q for feat/q (exists, not checked out), r for feat/r
   * (never made). Saved with the binary, as an agent does.
   */
  proposals: (root, dir) => {
    const work = baseRepo(root, dir);
    const base = git(work, 'rev-parse', '--short=12', 'HEAD');
    git(work, 'branch', 'feat/q');
    git(work, 'switch', '-q', '-c', 'feat/p');
    const save = (name, title, branch, items) => {
      const file = join(root, `.${dir}-${name}.json`);
      writeFileSync(file, proposalJson(title, base, branch, items));
      const r = cg(work, 'proposal', 'save', '--file', file, '--note', 'first', '--name', name);
      if (r.code !== 0) throw new Error(`proposal save ${name}: ${r.err}`);
    };
    save('p', 'Add a cache', 'feat/p', [
      { id: 'a1', op: 'add', type: 'org.example.core.Cache', kind: 'class' },
      { id: 'e1', op: 'edge', from: 'org.example.app.Service', to: 'org.example.core.Cache', kind: 'uses' }]);
    save('q', 'Remove the writer', 'feat/q', [{ id: 'r1', op: 'remove', type: 'org.example.core.Writer' }]);
    save('r', 'Move the reader', 'feat/r', [{ id: 'm1', op: 'move', type: 'org.example.core.Reader', to: 'org.example.app.Reader' }]);
    return work;
  },
};

/**
 * The open PRs of the stack scenario, as `gh pr list --json` prints them, with the head SHAs from origin: #11 (feat/a
 * on dev), #12 (feat/b on feat/a), #13 (feat/c on feat/b), a sibling #10 (feat/s on feat/b), a PR from a fork (#15)
 * whose head branch has the name feat/a, and an unrelated #20. Stack discovery from #12 gives #11, #12, #13: of two
 * siblings it follows the first in the order of gh, not the lowest number.
 */
export function stackPrs(work) {
  const head = branch => git(work, 'ls-remote', 'origin', `refs/heads/${branch}`).split('\t')[0];
  const pr = (number, branch, base, title, extra = {}) => ({
    number, title, headRefName: branch, headRefOid: head(branch), baseRefName: base, baseRefOid: head(base),
    state: 'OPEN', isCrossRepository: false, body: `The body of #${number}.`, ...extra,
  });
  return [
    { ...pr(20, 'dev', 'dev', 'Unrelated'), headRefName: 'feat/other' },
    pr(13, 'feat/c', 'feat/b', 'Index the store'),
    pr(10, 'feat/s', 'feat/b', 'A sibling of #13'),
    pr(12, 'feat/b', 'feat/a', 'The service uses the cache'),
    pr(11, 'feat/a', 'dev', 'Add a cache'),
    pr(15, 'feat/a', 'dev', 'From a fork', { isCrossRepository: true }),
  ];
}

/**
 * The plan p of the proposals scenario half done in the working tree: the planned class Cache is added, the planned
 * edge Service → Cache is not. Two changes are not planned: CacheStats uses Cache (it follows from the plan), and Banner
 * has no edge to a planned type (it is not connected to the plan).
 */
export function halfDone(work) {
  write(work, ...javaFile('core', 'org.example.core.Cache', 'public class $ { }'));
  write(work, ...javaFile('core', 'org.example.core.CacheStats', 'public class $ { Cache cache; }'));
  write(work, ...javaFile('app', 'org.example.app.Banner', 'public class $ { }'));
}

/**
 * Builds the named scenarios (all when none) under root. A name "scenario:copy" builds another copy of the scenario in
 * its own folder, for tests that run at the same time. Returns name → clone directory.
 */
export function build(root, names = Object.keys(SCENARIOS)) {
  mkdirSync(root, { recursive: true });
  const dirs = {};
  for (const name of names) {
    const [scenario, copy] = name.split(':');
    if (!SCENARIOS[scenario]) throw new Error('no scenario ' + scenario);
    dirs[name] = SCENARIOS[scenario](resolve(root), copy ? `${scenario}-${copy}` : scenario);
  }
  return dirs;
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const [root, ...names] = process.argv.slice(2);
  if (!root) {
    console.error('use: node tests/scenarios/build.mjs <root> [name ...]');
    process.exit(2);
  }
  if (!existsSync(BIN)) console.error(`note: ${BIN} is missing; the proposals scenario needs it`);
  for (const [name, dir] of Object.entries(build(root, names.length ? names : undefined))) console.log(`${name}\t${dir}`);
}
