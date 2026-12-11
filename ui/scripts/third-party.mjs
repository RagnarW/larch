// Writes public/THIRD-PARTY.txt: the name, version, source and license text of each package that the UI bundle holds
// (the dependencies, not the dev dependencies). Vite copies public/ into dist/, and the binary embeds dist/, so the
// notices go wherever the binary goes. Run it after a change to the dependencies: npm run notices.
import { execFileSync } from 'node:child_process';
import { readdirSync, readFileSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const ui = join(dirname(fileURLToPath(import.meta.url)), '..');
const dirs = execFileSync('npm', ['ls', '--omit=dev', '--all', '--parseable'], { cwd: ui, encoding: 'utf8' })
  .trim().split('\n').filter(d => d.includes('node_modules'));
const packages = [...new Set(dirs)].map(dir => {
  const pkg = JSON.parse(readFileSync(join(dir, 'package.json'), 'utf8'));
  const file = readdirSync(dir).find(f => /^licen[cs]e/i.test(f));
  if (!file) throw new Error(`${pkg.name} has no license file`);
  const repo = typeof pkg.repository === 'string' ? pkg.repository : pkg.repository?.url ?? pkg.homepage ?? '';
  return { name: pkg.name, version: pkg.version, license: pkg.license, repo: repo.replace(/^git\+/, ''),
    text: readFileSync(join(dir, file), 'utf8').trim() };
}).sort((a, b) => a.name.localeCompare(b.name));

const line = '-'.repeat(78);
const text = ['The Larch UI bundles these packages. Their licenses follow.', '',
  ...packages.map(p => `${p.name} ${p.version} (${p.license}), source: ${p.repo}`), '',
  ...packages.flatMap(p => [line, `${p.name} ${p.version}`, line, '', p.text, ''])].join('\n');
writeFileSync(join(ui, 'public/THIRD-PARTY.txt'), text);
console.log(`public/THIRD-PARTY.txt: ${packages.length} packages`);
