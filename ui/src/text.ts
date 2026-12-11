// Text measuring for node sizes, and HTML escaping.

const ctx = document.createElement('canvas').getContext('2d')!;
export const FONT = 'Inter, ui-sans-serif, system-ui, -apple-system, "Segoe UI", sans-serif';

export function textW(s: string, size: number, weight = 400): number {
  ctx.font = `${weight} ${size}px ${FONT}`;
  return Math.ceil(ctx.measureText(s).width);
}

/** Cuts the start of `s` until it fits: "…ckages · 3 changed". */
export function fitText(s: string, size: number, weight: number, max: number): string {
  if (textW(s, size, weight) <= max) return s;
  let lo = 0, hi = s.length;
  while (lo < hi) {
    const mid = (lo + hi + 1) >> 1;
    if (textW('…' + s.slice(s.length - mid), size, weight) <= max) lo = mid; else hi = mid - 1;
  }
  return '…' + s.slice(s.length - lo);
}

/** org.example.shop → o.example.shop → o.e.shop, until it fits. */
export function abbrev(prefix: string, size: number, max: number): string {
  const parts = prefix.split('.');
  for (let i = 0; i < parts.length; i++) {
    const s = parts.map((x, j) => j < i ? x[0] : x).join('.');
    if (textW(s, size) <= max) return s;
  }
  return fitText(parts.map((x, j) => j < parts.length - 1 ? x[0] : x).join('.'), size, 400, max);
}

export function esc(s: string): string {
  return s.replace(/[&<>"']/g, c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]!));
}
