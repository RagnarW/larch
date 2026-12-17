// Writes the notices of the Rust crates that the larch binary holds for one target: the name, version, license and
// source of each crate, then its license files. A release archive carries this file next to the binary.
// Use: node scripts/rust-notices.mjs TARGET OUT   (for example aarch64-apple-darwin THIRD-PARTY-RUST.txt)
import { execFileSync } from 'node:child_process';
import { readdirSync, readFileSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';

const [target, out] = process.argv.slice(2);
if (!target || !out) {
  console.error('use: node scripts/rust-notices.mjs TARGET OUT');
  process.exit(2);
}
const meta = JSON.parse(execFileSync('cargo', ['metadata', '--format-version', '1', '--locked', '--filter-platform', target],
  { encoding: 'utf8', maxBuffer: 64 << 20 }));
const byId = new Map(meta.packages.map(p => [p.id, p]));
const nodes = new Map(meta.resolve.nodes.map(n => [n.id, n]));

// The crates that the binary links: from the larch crate, along dependencies that are not dev dependencies.
const seen = new Set();
const todo = [meta.packages.find(p => p.name === 'larch' && p.source === null).id];
while (todo.length) {
  const id = todo.pop();
  if (seen.has(id)) continue;
  seen.add(id);
  for (const d of nodes.get(id).deps) if (d.dep_kinds.some(k => k.kind !== 'dev')) todo.push(d.pkg);
}

// For a crate whose package has no license file: the standard text, with the authors of the crate as the holders.
const MIT = holders => `MIT License

Copyright (c) ${holders}

Permission is hereby granted, free of charge, to any person obtaining a copy of this software and associated
documentation files (the "Software"), to deal in the Software without restriction, including without limitation the
rights to use, copy, modify, merge, publish, distribute, sublicense, and/or sell copies of the Software, and to permit
persons to whom the Software is furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all copies or substantial portions of the
Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE
WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR
COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR
OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.`;

const crates = [...seen].map(id => byId.get(id))
  // Our own crates, and the vendored grammar, whose license file is added below.
  .filter(p => p.source !== null || p.manifest_path.includes('/vendor/'))
  .map(p => {
    const dir = dirname(p.manifest_path);
    const files = readdirSync(dir).filter(f => /^(licen[cs]e|copying|notice)/i.test(f)).sort();
    let texts = files.map(f => readFileSync(join(dir, f), 'utf8').trim());
    if (!texts.length) {
      if (!/\bMIT\b/.test(p.license ?? '')) throw new Error(`${p.name} ${p.version} has no license file, license ${p.license}`);
      texts = [MIT((p.authors ?? []).join(', ') || `the authors of ${p.name}`)];
    }
    return { name: p.name, version: p.version, license: p.license, repo: p.repository ?? '', texts };
  })
  .sort((a, b) => a.name.localeCompare(b.name) || a.version.localeCompare(b.version));

const line = '-'.repeat(78);
const text = [`The larch binary for ${target} holds these Rust crates. Their licenses follow. The licenses of the`,
  'packages in the UI are in THIRD-PARTY-UI.txt, and the binary serves them at /THIRD-PARTY.txt.', '',
  ...crates.map(c => `${c.name} ${c.version} (${c.license}), source: ${c.repo}`), '',
  ...crates.flatMap(c => [line, `${c.name} ${c.version}`, line, '', c.texts.join('\n\n'), ''])].join('\n');
writeFileSync(out, text);
console.log(`${out}: ${crates.length} crates`);
