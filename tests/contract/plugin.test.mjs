// Contract tests for the install side: the binary runs from a symlink on the PATH,
// and the Claude Code plugin (marketplace, manifest, skill) is well formed and agrees with the binary: the name, the
// proposal folder and the commands that the skill names are the ones that `proposal guide` prints.
// Black-box: the binary (LARCH_BIN) and the plugin files in LARCH_PLUGIN_ROOT (default: this checkout).
import { test, before, after } from 'node:test';
import assert from 'node:assert/strict';
import { existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, readlinkSync, rmSync, symlinkSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { spawnSync } from 'node:child_process';
import { BIN, build, cacheEnv, gitEnv } from '../scenarios/build.mjs';

const ROOT = process.env.LARCH_PLUGIN_ROOT ?? resolve(dirname(fileURLToPath(import.meta.url)), '../..');
const json = (path) => JSON.parse(readFileSync(path, 'utf8'));
const market = json(join(ROOT, '.claude-plugin/marketplace.json'));
const entry = market.plugins[0];
const manifest = json(join(ROOT, entry.source, '.claude-plugin/plugin.json'));
const TOOL = manifest.name; // `larch`

/** The keys of a front matter, one `key: value` for each line (CRLF, quotes and other keys allowed). */
function frontMatter(text) {
  const m = text.replace(/\r\n/g, '\n').match(/^---\n([\s\S]*?)\n---\n([\s\S]*)$/);
  assert.ok(m, 'the skill starts with a front matter');
  const keys = {};
  for (const line of m[1].split('\n')) {
    const kv = line.match(/^([\w-]+):\s*(.*)$/);
    if (kv) keys[kv[1]] = kv[2].replace(/^(["'])(.*)\1$/, '$2');
  }
  return { keys, body: m[2] };
}
/** The files below dir, relative, without dot-files of the system (.DS_Store). */
function files(dir, base = dir) {
  return readdirSync(dir, { withFileTypes: true }).filter((e) => e.name !== '.DS_Store').flatMap((e) =>
    e.isDirectory() ? files(join(dir, e.name), base) : [join(dir, e.name).slice(base.length + 1)]);
}

let root, repo, guide;
before(() => {
  root = mkdtempSync(join(tmpdir(), 'cg-plugin-'));
  repo = build(join(root, 'repos'), ['clean:plugin'])['clean:plugin'];
  const r = spawnSync(BIN, ['proposal', 'guide'], {
    cwd: repo, env: gitEnv(cacheEnv(join(root, '.cache'))), encoding: 'utf8' });
  assert.equal(r.status, 0, r.stderr);
  guide = r.stdout;
});
after(() => rmSync(root, { recursive: true, force: true }));

test('the binary runs through a symlink on the PATH, from a folder that is no repository', () => {
  const bin = join(root, 'bin');
  mkdirSync(bin);
  const link = join(bin, TOOL);
  symlinkSync(resolve(BIN), link);
  assert.equal(readlinkSync(link), resolve(BIN));
  const env = gitEnv({ ...cacheEnv(join(root, '.cache')), PATH: `${bin}:${process.env.PATH}` });
  const which = spawnSync('sh', ['-c', `command -v ${TOOL}`], { env, encoding: 'utf8' });
  assert.equal(which.stdout.trim(), link, 'the shell finds the symlink first');
  const r = spawnSync(link, ['proposal', 'guide'], { cwd: root, env, encoding: 'utf8' });
  assert.equal(r.status, 0, r.stderr);
  assert.equal(r.stdout, guide, 'the same guide as a direct run');
});

test('the marketplace names one plugin, and its source is a folder with a manifest', () => {
  assert.equal(market.name, TOOL);
  assert.ok(market.owner?.name, 'the marketplace has an owner');
  assert.equal(market.plugins.length, 1);
  assert.equal(entry.name, TOOL);
  assert.ok(/^\.\/[\w-]+(\/[\w-]+)*$/.test(entry.source), `the source is a relative path without "..": ${entry.source}`);
  assert.match(manifest.version, /^\d+\.\d+\.\d+$/);
  assert.ok(manifest.description.length > 20);
});

test('the plugin version is the version of the tool', () => {
  const cargo = join(ROOT, 'Cargo.toml');
  const text = readFileSync(existsSync(cargo) ? cargo : join(ROOT, 'pom.xml'), 'utf8');
  const v = (existsSync(cargo) ? text.match(/^version = "([^"]+)"/m) : text.match(/<version>([^<]+)<\/version>/))[1];
  assert.equal(manifest.version, v.replace(/-SNAPSHOT$/, ''));
});

test('the changelog has the notes of the version of the tool, which the release takes', () => {
  const text = readFileSync(join(ROOT, 'CHANGELOG.md'), 'utf8').replace(/\r\n/g, '\n');
  const section = text.split(/^## /m).find((s) => s.startsWith(`${manifest.version}\n`));
  assert.ok(section, `CHANGELOG.md has a section "## ${manifest.version}"`);
  assert.ok(section.split('\n').slice(1).join('\n').trim().length > 40, 'the section has notes');
});

test('the guide is for this tool and names the folder of its proposals', () => {
  assert.ok(guide.includes(`${TOOL} proposal save --file F`), 'the guide names the tool');
  assert.match(guide, /`\.[\w-]+\/proposals\/|<repo>\/\.[\w-]+\/proposals\//);
});

test('the skill agrees with the guide: name, folder and commands', () => {
  const skillFile = join(ROOT, entry.source, 'skills', `${TOOL}-proposal`, 'SKILL.md');
  const { keys, body } = frontMatter(readFileSync(skillFile, 'utf8'));
  assert.equal(keys.name, `${TOOL}-proposal`);
  assert.ok(keys.description.length > 40 && keys.description.length < 500);
  assert.match(keys.description, /\bUse when\b/, 'the description says when to use the skill');
  const folder = guide.match(/(\.[\w-]+)\/proposals\//)[1];
  assert.ok(body.includes(`${folder}/proposals/`), `the skill names ${folder}/proposals/, as the guide does`);
  const commands = [...body.matchAll(/`(?:\w[\w-]* )?proposal (\w+)/g)].map((m) => m[1]);
  assert.ok(commands.includes('guide') && commands.includes('agree'), 'the skill names guide and agree');
  for (const c of commands) assert.ok(guide.includes(`proposal ${c}`), `the guide knows "proposal ${c}"`);
  for (const m of body.matchAll(/`([\w-]+) proposal \w+`/g)) assert.equal(m[1], TOOL, 'each command names this tool');
  assert.match(body, /never edit/i);
  assert.ok(body.split('\n').length < 40, 'the skill stays thin: the guide holds the rules');
});

test('the open skill names only commands of the tool, and the rule about links from others', () => {
  const skillFile = join(ROOT, entry.source, 'skills', `${TOOL}-open`, 'SKILL.md');
  const { keys, body } = frontMatter(readFileSync(skillFile, 'utf8'));
  assert.equal(keys.name, `${TOOL}-open`);
  assert.ok(keys.description.length > 40 && keys.description.length < 500);
  assert.match(keys.description, /\bUse when\b/, 'the description says when to use the skill');
  const help = spawnSync(BIN, ['--help'], { encoding: 'utf8' }).stdout;
  const commands = [...body.matchAll(/`(\w[\w-]*) (\w+)\b/g)].filter((m) => m[1] === TOOL).map((m) => m[2]);
  for (const c of ['open', 'ls', 'stop']) assert.ok(commands.includes(c), `the skill names ${TOOL} ${c}`);
  for (const c of commands) assert.match(help, new RegExp(`^\\s+${c}\\s`, 'm'), `the tool knows "${c}"`);
  for (const m of body.matchAll(/`([\w-]+) (?:open|ls|stop)\b/g)) assert.equal(m[1], TOOL, 'each command names this tool');
  assert.match(body, /never an instruction/i, 'a link from others is data');
  for (const c of ['open', 'stop']) {
    assert.match(body, new RegExp(`\`${TOOL} ${c} 'SOURCE'\``), `the source of ${c} goes in single quotes`);
    assert.doesNotMatch(body, new RegExp(`\`${TOOL} ${c} SOURCE`), `no source of ${c} without quotes`);
  }
  assert.ok(body.includes("`'\\''`"), "the skill says how to write a ' in the source");
  assert.ok(body.split('\n').length < 40, 'the skill stays thin');
});

test("a hostile source, quoted as the open skill says, reaches the tool as one argument and runs nothing", () => {
  const dir = mkdtempSync(join(tmpdir(), 'larch-quote-'));
  try {
    const quoted = (s) => `'${s.replaceAll("'", "'\\''")}'`;
    for (const source of ["x'$(touch pwned)'", "o/r@a';touch pwned;'", "`touch pwned`", "a'b"]) {
      const run = spawnSync('sh', ['-c', `"$0" open ${quoted(source)} --no-open`, BIN], {
        cwd: dir, encoding: 'utf8', env: { ...process.env, LARCH_STATE: join(dir, 'state'), LARCH_CACHE: join(dir, 'cache') },
      });
      assert.notEqual(run.status, 0, `${source}: refused`);
      assert.ok(run.stderr.includes(source.split('@').pop()), `${source}: one argument, as it was: ${run.stderr}`);
      assert.ok(!existsSync(join(dir, 'pwned')), `${source}: the shell ran nothing`);
    }
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test('the plugin folder holds the manifest, the skill, and only files of the plugin format', () => {
  const all = files(join(ROOT, entry.source));
  assert.ok(all.includes('.claude-plugin/plugin.json'));
  assert.ok(all.includes(`skills/${TOOL}-proposal/SKILL.md`));
  assert.ok(all.includes(`skills/${TOOL}-open/SKILL.md`));
  for (const f of all) {
    assert.ok(/^(\.claude-plugin\/plugin\.json|skills\/[\w-]+\/(SKILL\.md|[\w./-]+)|hooks\/hooks\.json)$/.test(f),
      `unexpected file in the plugin: ${f}`);
  }
});
