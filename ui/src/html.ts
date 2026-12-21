// HTML of text that comes from a repository or from GitHub. Such text is hostile: a pull request can hold any text,
// and names come from the code of anyone. No DOM here, so the unit tests run in Node.

export function esc(s: string): string {
  return s.replace(/[&<>"']/g, c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]!));
}

/** The URL when it is https, else undefined. `esc()` does not stop `javascript:` in an `href`. */
export function httpsUrl(url: string | undefined): string | undefined {
  return url !== undefined && /^https:\/\/[^\s/]/.test(url) ? url : undefined;
}

/** Text with each https URL as a link. Other text, `http://` URLs too, stays text. The URLs are found in the text
 * before it is escaped, so `<https://x.com>` links `https://x.com`, not `https://x.com&gt;`. */
export function linkify(s: string): string {
  let html = '', at = 0;
  for (const m of s.matchAll(/https:\/\/[^\s<>"')]+/g)) {
    const url = esc(m[0]);
    html += esc(s.slice(at, m.index)) + `<a href="${url}" target="_blank" rel="noopener">${url}</a>`;
    at = m.index + m[0].length;
  }
  return html + esc(s.slice(at));
}

/** The title of the browser tab: the source first, so tabs of several servers can be told apart. */
export function pageTitle(source: string): string {
  return source ? `${source} · Larch` : 'Larch';
}
