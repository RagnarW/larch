// Unit tests for the HTML of text that comes from a repository or from GitHub: it is hostile.
// Run: node --test test/ (Node 22.18 or later runs TypeScript without a build step).
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { esc, httpsUrl, linkify, pageTitle } from '../src/html.ts';

test('esc escapes the characters of HTML', () => {
  assert.equal(esc(`<a href="x" onclick='y'>&</a>`), '&lt;a href=&quot;x&quot; onclick=&#39;y&#39;&gt;&amp;&lt;/a&gt;');
});

test('only an https URL can be a link', () => {
  assert.equal(httpsUrl('https://github.com/o/r/pull/1'), 'https://github.com/o/r/pull/1');
  for (const url of ['javascript:alert(1)', 'JavaScript:alert(1)', ' javascript:alert(1)', 'http://github.com/o/r',
    'data:text/html,x', 'vbscript:x', '//evil.com/x', '/relative', 'https:', '', undefined]) {
    assert.equal(httpsUrl(url), undefined, String(url));
  }
});

test('linkify links https URLs only, and escapes the rest', () => {
  assert.equal(linkify('see https://github.com/o/r/pull/1 now'),
    'see <a href="https://github.com/o/r/pull/1" target="_blank" rel="noopener">https://github.com/o/r/pull/1</a> now');
  assert.equal(linkify('see http://example.com now'), 'see http://example.com now');
  assert.equal(linkify('javascript:alert(1) <b>'), 'javascript:alert(1) &lt;b&gt;');
  // A quote ends the URL, so it cannot end the attribute.
  assert.equal(linkify('https://x.com/"onmouseover="alert(1)'),
    '<a href="https://x.com/" target="_blank" rel="noopener">https://x.com/</a>&quot;onmouseover=&quot;alert(1)');
  assert.equal(linkify('<https://x.com/a> and (https://x.com/b) & https://x.com/c?a=1&b=2'),
    '&lt;<a href="https://x.com/a" target="_blank" rel="noopener">https://x.com/a</a>&gt; and '
    + '(<a href="https://x.com/b" target="_blank" rel="noopener">https://x.com/b</a>) &amp; '
    + '<a href="https://x.com/c?a=1&amp;b=2" target="_blank" rel="noopener">https://x.com/c?a=1&amp;b=2</a>');
});

test('the page title names the source', () => {
  assert.equal(pageTitle('neo4j/neo4j · PR #123'), 'neo4j/neo4j · PR #123 · Larch');
  assert.equal(pageTitle(''), 'Larch');
});
