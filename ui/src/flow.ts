// The Flow tab: one saved flow as a plain grid. One row per lane, one column per step in flow order, decisions as
// diamonds, hand-offs as arrows with their kind and what they carry. No ELK, so the layout is stable and calm.
import type { Data, FlowAnchor, FlowEntry, FlowPath, FlowStep, StepCommit } from './model';
import { esc } from './html';
import { textW } from './text';

/** A step on the chosen path, with the marks of the selection and of its history. */
export interface StepView {
  step: FlowStep;
  title: string;
  description: string;
  anchors: FlowAnchor[];   // primary first
  history: StepCommit[];
  branch: boolean;         // the selection touches an anchor of the step
  isNew: boolean;          // a commit in the history window added an anchor file
  drift: number | null;    // commits on the primary anchor files after checkedAt
  resolved: Map<FlowAnchor, number | null>; // anchors of the path (primary first) to their type id at the position; null: missing
}

/** The path `path` of a flow, or its default path, or its first. */
export function currentPath(entry: FlowEntry, path: string | null): FlowPath | undefined {
  const paths = entry.flow.paths;
  return paths.find(x => x.id === path) ?? paths.find(x => x.default) ?? paths[0];
}

/** The flows that the selection touches, most touched steps first, with the numbers of the touched steps. */
export function touchedFlows(data: Data, key: string): { entry: FlowEntry; numbers: number[] }[] {
  return data.flows
    .map(entry => {
      const ids = new Set(entry.touched[key] ?? []);
      return { entry, numbers: entry.flow.steps.filter(s => ids.has(s.id)).map(s => s.number) };
    })
    .filter(x => x.numbers.length)
    .sort((a, b) => b.numbers.length - a.numbers.length);
}

/** The steps of a flow on a path, with marks for selection `key` at position `pos`. */
export function stepViews(entry: FlowEntry, path: string, key: string, pos: number): StepView[] {
  const touched = new Set(entry.touched[key] ?? []);
  return entry.flow.steps.map((step, i) => {
    const info = entry.steps[i];
    const v = step.variants?.[path];
    const anchors = [...(v?.anchors ?? step.anchors)].sort((a, b) => +(a.role !== 'primary') - +(b.role !== 'primary'));
    const at = info.anchors.filter(a => a.pos <= pos).pop() ?? info.anchors[0];
    const resolved = new Map(anchors.map(a => [a, at?.anchors[a.fqn] ?? null] as const));
    return {
      step, anchors, history: info.history,
      title: v?.title ?? step.title,
      description: v?.description ?? step.description,
      branch: touched.has(step.id),
      isNew: info.history.some(c => c.new),
      drift: info.drift,
      resolved,
    };
  });
}

/** The marks of a step as short texts: new, changed with a count, drift, anchor missing. */
export function markTexts(v: StepView): { cls: string; text: string; title: string }[] {
  const marks: { cls: string; text: string; title: string }[] = [];
  if (v.isNew) marks.push({ cls: 'm-new', text: '★ new', title: 'A commit in the history window added an anchor file' });
  if (v.history.length) marks.push({ cls: 'm-changed', text: `✎ ${v.history.length}`, title: `${v.history.length} commits on the anchor files in the history window` });
  if (v.drift) marks.push({ cls: 'm-drift', text: `⚑ drift ${v.drift}`, title: `${v.drift} commits since the flow was checked` });
  const missing = [...v.resolved].filter(([, id]) => id === null).map(([a]) => a.fqn);
  if (missing.length) marks.push({ cls: 'm-missing', text: 'anchor missing', title: missing.join('\n') });
  return marks;
}

const LANE_W = 120, COL_W = 146, CARD_W = 118, CARD_H = 64, ROW_H = 132, TOP = 8, LINE = 14;

/** Splits `s` into at most `max` lines that fit `width`. A line that does not fit ends with an ellipsis. */
function wrap(s: string, size: number, weight: number, width: number, max: number): string[] {
  const lines: string[] = [];
  for (const w of s.split(/ +/)) {
    const last = lines[lines.length - 1];
    if (last !== undefined && (lines.length === max || textW(last + ' ' + w, size, weight) <= width)) lines[lines.length - 1] = last + ' ' + w;
    else lines.push(w);
  }
  return lines.map(l => textW(l, size, weight) <= width ? l : fitEnd(l, size, weight, width));
}
function fitEnd(s: string, size: number, weight: number, width: number): string {
  while (s.length > 1 && textW(s + '…', size, weight) > width) s = s.slice(0, -1);
  return s + '…';
}

/** Draws the flow into `el`. `onPick` gets the id of a clicked step. */
export function drawFlow(el: HTMLElement, entry: FlowEntry, views: StepView[], picked: string | null,
  onPick: (id: string) => void) {
  const { lanes, handoffs } = entry.flow;
  const col = new Map(views.map((v, i) => [v.step.id, i]));
  const row = new Map(lanes.map((l, i) => [l.id, i]));
  const box = (id: string) => {
    const c = col.get(id)!, r = row.get(views[c].step.lane) ?? 0;
    const x = LANE_W + c * COL_W + (COL_W - CARD_W) / 2, y = TOP + r * ROW_H + (ROW_H - CARD_H) / 2;
    return { x, y, cx: x + CARD_W / 2, cy: y + CARD_H / 2 };
  };
  const width = LANE_W + views.length * COL_W + 16, height = TOP * 2 + lanes.length * ROW_H;
  const parts: string[] = [];

  lanes.forEach((l, i) => {
    const y = TOP + i * ROW_H, n = wrap(l.name, 12, 600, LANE_W - 20, 2).length;
    parts.push(`<g class="flow-lane"><rect x="0" y="${y}" width="${width}" height="${ROW_H}" class="${i % 2 ? 'odd' : ''}"/>`
      + `<text class="lane-name">${wrap(l.name, 12, 600, LANE_W - 20, 2).map((s, j) => `<tspan x="12" y="${y + ROW_H / 2 - 4 - (n - 1 - j) * LINE}">${esc(s)}</tspan>`).join('')}</text>`
      + `<text x="12" y="${y + ROW_H / 2 + 11}" class="lane-kind">${esc(l.kind)}</text></g>`);
  });

  for (const h of handoffs) {
    if (!col.has(h.from) || !col.has(h.to)) continue;
    const a = box(h.from), b = box(h.to);
    const forward = col.get(h.to)! > col.get(h.from)!;
    const x1 = a.x + CARD_W, x2 = forward ? b.x : b.x + CARD_W, bend = forward ? (x2 - x1) / 2 : 40;
    const d = `M${x1},${a.cy} C${x1 + bend},${a.cy} ${x2 + (forward ? -bend : 40)},${b.cy} ${x2},${b.cy}`;
    const label = `${h.kind} · ${h.carries}`;
    const ly = Math.min(a.y, b.y) - 8, lx = forward ? (x1 + x2) / 2 : (a.cx + b.cx) / 2;
    parts.push(`<g class="flow-handoff"><title>${esc(label)}</title><path d="${d}" marker-end="url(#flow-arrow)"/>`
      + `<text x="${lx}" y="${ly}" text-anchor="middle">${esc(textW(label, 10, 500) <= COL_W - 8 ? label : fitEnd(label, 10, 500, COL_W - 8))}</text></g>`);
  }

  for (const v of views) {
    const b = box(v.step.id);
    const decision = v.step.kind === 'decision';
    const shape = decision
      ? `<polygon class="shape" points="${b.cx},${b.y - 6} ${b.x + CARD_W},${b.cy} ${b.cx},${b.y + CARD_H + 6} ${b.x},${b.cy}"/>`
      : `<rect class="shape" x="${b.x}" y="${b.y}" width="${CARD_W}" height="${CARD_H}" rx="8"/>`;
    const lines = wrap(`${v.step.number} ${v.title}`, 12, 600, decision ? CARD_W * 0.66 : CARD_W - 18, 3);
    const ty = b.cy - (lines.length - 1) * LINE / 2 + 4;
    const text = lines.map((s, i) => `<tspan x="${b.cx}" y="${ty + i * LINE}">${esc(s)}</tspan>`).join('');
    const marks = markTexts(v);
    const markLine = marks.length ? `<text class="marks" x="${b.cx}" y="${b.y + CARD_H + (decision ? 22 : 16)}" text-anchor="middle">`
      + marks.map((m, i) => `${i ? '<tspan class="sep"> · </tspan>' : ''}<tspan class="${m.cls}">${esc(m.text)}</tspan>`).join('') + '</text>' : '';
    const tip = [v.title, ...(v.branch ? ['Changed by the selection'] : []), ...marks.map(m => m.title)].join('\n');
    parts.push(`<g class="flow-step${decision ? ' decision' : ''}${v.step.id === picked ? ' picked' : ''}" data-step="${esc(v.step.id)}">`
      + `<title>${esc(tip)}</title>${shape}<text class="title" text-anchor="middle">${text}</text>`
      + (v.branch ? `<rect class="branch-mark" x="${b.x + CARD_W - 15}" y="${b.y + (decision ? -2 : 5)}" width="10" height="10" rx="2.5"/>` : '')
      + markLine + '</g>');
  }

  // The flow shrinks to fit the width, down to 78 % of its size. Below that the view scrolls.
  el.innerHTML = `<svg class="flow-svg" viewBox="0 0 ${width} ${height}" style="max-width:${width}px;min-width:${Math.round(width * 0.78)}px">`
    + '<defs><marker id="flow-arrow" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="7" markerHeight="7" orient="auto-start-reverse">'
    + '<path d="M0,0 L10,5 L0,10 z"/></marker></defs>' + parts.join('') + '</svg>';
  el.querySelectorAll<SVGGElement>('.flow-step').forEach(g => g.addEventListener('click', () => onPick(g.dataset.step!)));
}
