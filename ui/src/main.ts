// The Larch UI: an architecture map of a PR stack. Pick a PR or a commit on the timeline; the map shows the
// modules, packages and classes that the selection changes, with the level of detail chosen by its size.
import { computeView, creations, isSnapshot, kindNames, prAt, pruneContext, prsTouching, RELATED_STEP, segName }
  from './model';
import type { Data, FlowEntry, Pos, PrInfo, ProposalCompare, ProposalItem, ProposalLink, ProposalSummary, Spec, Sync, Toggles, TypeInfo } from './model';
import { buildGraph, moduleName } from './graph';
import type { ClassEdge, ClassNode, Graph, Lod, Overrides } from './graph';
import { layout, withLabels } from './layout';
import { createMap, edgeCountText, nameOf } from './render';
import type { Picked } from './render';
import { describeClass, describeShort, summaryText } from './describe';
import { esc, httpsUrl, linkify, pageTitle } from './html';
import { buildView, type Building } from './progress';
import { currentPath, drawFlow, markTexts, stepViews, touchedFlows } from './flow';
import type { StepView } from './flow';
import { merge, shareContext, union } from './split';
import type { Merged } from './split';

const $ = <T extends HTMLElement = HTMLElement>(id: string) => document.getElementById(id) as T;
const hashParams = () => new URLSearchParams(location.hash.slice(1));
const animations = !hashParams().has('noanim');

type Mode = 'upto' | 'commit';
type ViewName = 'map' | 'flow';
let data: Data | null = null;
const state = {
  pr: null as number | null,  // null: the whole stack
  pos: 0,                     // the commit the view ends at
  plan: false,                // the proposal position is selected (it always draws the version that counts)
  listed: null as number | null,  // the version whose items the Plan part lists, when it is the version on the map
  mode: 'upto' as Mode,       // 'upto': PR base → pos; 'commit': pos-1 → pos
  lod: 'auto' as Lod,
  toggles: { prod: true, test: false, unit: true, ctx: false, testView: false } as Toggles,
  split: false,               // Plan view: the plan and the code of its branch side by side (#compare)
  relatedLimit: RELATED_STEP,
  picked: null as Picked,
  ov: { pkg: new Map(), mod: new Map() } as Overrides,
  view: 'map' as ViewName,    // the architecture map, or the Flow tab
  flow: null as string | null,  // the id of the flow in the Flow tab
  path: null as string | null,  // the path in the Flow tab; null: the default path
  step: null as string | null,  // the picked step in the Flow tab
  proposal: null as string | null,  // a proposal opened off its branch: data is then its own timeline
};
/** The branch timeline while a proposal is open off its branch; live updates go here and wait. */
let branchData: Data | null = null;
let graph: Graph | null = null;
/** The split view: the graph of the code (right pane), and the data both graphs use (the plan with the code's types). */
let codeGraph: Graph | null = null;
let viewData: Data | null = null;
/** The pane of the last pick in the split view: the details panel describes the box there. */
let pickedPane: 'plan' | 'code' = 'plan';
let generation = 0;

const map = createMap($('canvas') as unknown as SVGSVGElement, {
  togglePkg, toggleMod, pick: p => { pickedPane = 'plan'; pick(p); }, picked: () => state.picked,
  moduleTitle: mi => viewData?.modules[mi] ?? '',
  zoomed: t => { if (codeGraph) map2.follow(t); },
  hovered: id => { if (codeGraph) map2.showHover(id); },
}, animations);
const map2 = createMap($('canvas2') as unknown as SVGSVGElement, {
  togglePkg, toggleMod, pick: p => { pickedPane = 'code'; pick(p); }, picked: () => state.picked,
  moduleTitle: mi => viewData?.modules[mi] ?? '',
  zoomed: t => map.follow(t),
  hovered: id => map.showHover(id),
}, animations);

// ---------------------------------------------------------------- selection

const prByNumber = (n: number | null) => data?.prs.find(p => p.number === n);
/**
 * Only a plan view (GET /api/proposal) has proposal positions: one for each version, in order, after the base. The
 * branch timeline has none.
 */
const hasPlanPos = () => data!.positions[data!.positions.length - 1]?.kind === 'proposal';
/** The position of version 1. */
const firstPlanPos = () => data!.positions.findIndex(p => p.kind === 'proposal');
/** The last real position. The proposal positions, when there are some, come after it. */
const lastPos = () => hasPlanPos() ? firstPlanPos() - 1 : data!.positions.length - 1;
/** The position of version n; by default the version that counts. */
const planPos = (n = data!.proposal!.counted) => firstPlanPos() + n - 1;
/** The version number at a proposal position. */
const versionAt = (pos: number) => pos - firstPlanPos() + 1;
/** In a plan view: 'commit' shows the changes from the version before, 'upto' the whole plan. Version 1 has no step. */
const planMode = (): Mode => state.mode === 'commit' && versionAt(state.pos) > 1 ? 'commit' : 'upto';
/** The plan view shows the version that counts, whole: the compare with the code is about this version only. */
const atCountedPlan = () => state.pos === planPos() && planMode() === 'upto';

function spec(): Spec {
  const d = data!;
  if (state.plan) {
    const n = versionAt(state.pos);
    return planMode() === 'commit'
      ? { key: 'c:' + state.pos, from: state.pos - 1, to: state.pos, label: `Plan v${n}, changes from v${n - 1}: ${d.proposal!.title}` }
      : { key: 'v:' + n, from: firstPlanPos() - 1, to: state.pos, label: `Plan v${n}: ${d.proposal!.title}` };
  }
  const pr = prByNumber(state.pr);
  if (!pr) {
    const w = d.selections.whole;
    return { key: 'whole', from: w.from, to: w.to, label: w.label };
  }
  const pos = d.positions[state.pos];
  const url = pr.url || undefined;
  if (state.mode === 'commit' && d.selections['c:' + state.pos]) {
    return { key: 'c:' + state.pos, from: state.pos - 1, to: state.pos, url, label: posLabel(pos) };
  }
  return { key: 'pr:' + pr.number, from: d.selections['pr:' + pr.number].from, to: state.pos, url,
    label: pr.kind !== 'pr' ? pr.title : `#${pr.number} ${pr.title}` };
}

/** "1a2b3c4d5e subject" for a commit; only the subject for a snapshot (its commit is internal). */
function posLabel(p: Pos): string {
  return isSnapshot(p) ? p.subject : `${p.sha.slice(0, 10)} ${p.subject}`;
}

/** Go to a PR up to a commit, one commit, or (pr = null) the whole stack. */
function go(pr: number | null, pos?: number, mode: Mode = state.mode) {
  const p = prByNumber(pr);
  const next = { pr: p ? p.number : null, pos: p ? Math.min(Math.max(pos ?? p.lastPos, p.firstPos), p.lastPos) : lastPos(), mode, plan: false };
  if (next.pr === state.pr && next.pos === state.pos && next.mode === state.mode && !state.plan) return;
  select(next);
}
/** Go to the version that counts. */
function goPlan() {
  if (state.plan) return;
  select({ pr: null, pos: planPos(), plan: true });
}
/** Go to the version at a proposal position (clamped to the versions). */
function goVersion(pos: number, mode: Mode = state.mode) {
  const clamped = Math.max(firstPlanPos(), Math.min(data!.positions.length - 1, pos));
  if (state.plan && clamped === state.pos && mode === state.mode) return;
  select({ pr: null, pos: clamped, plan: true, mode });
}
function select(next: Partial<typeof state>) {
  Object.assign(state, next);
  state.ov.pkg.clear(); state.ov.mod.clear();
  state.picked = null;
  state.relatedLimit = RELATED_STEP;
  resetMaps();
  void update();
}
function resetMaps() {
  map.reset();
  map2.reset();
}
function goPos(pos: number, mode: Mode = state.mode) {
  if (hasPlanPos()) { goVersion(pos, mode); return; }
  const clamped = Math.max(1, Math.min(lastPos(), pos));
  go(prAt(data!, clamped).number, clamped, mode);
}

/** Computes the view, lays it out and draws it. `anchor` keeps that box in place on the screen. */
async function update(anchor?: string) {
  if (!data) return;
  const gen = ++generation;
  writeHash();
  renderTrack();
  renderControls();
  busy('map', 'Loading…');
  // Paint the new controls before the work, so a click always shows at once. A newer update cancels this one.
  await nextFrame();
  if (gen !== generation) return;
  const split = splitOn();
  let g: Graph, gCode: Graph | null = null, whole: Graph, vd: Data = data;
  if (split) {
    // One layout for both panes: the union of the plan and the code, with the same boxes open.
    const m = merged();
    vd = m.data;
    const [plan0, code0] = shareContext(computeView(vd, spec(), state.toggles, state.relatedLimit, false),
      m.remap(computeView(branchData!, wholeSpec(branchData!), state.toggles, state.relatedLimit, false)));
    // A context type with no edge in its pane stays when the other pane shows it: one layout for both.
    const ids = (v: typeof plan0) => new Set(v.nodes.keys());
    const plan = pruneContext(plan0, ids(pruneContext(code0)));
    const code = pruneContext(code0, ids(pruneContext(plan0)));
    whole = buildGraph(vd, union(plan, code), state.lod, state.ov, state.toggles.ctx);
    const shape = { open: whole.open, modClosed: whole.modClosed };
    g = buildGraph(vd, plan, state.lod, state.ov, state.toggles.ctx, shape);
    gCode = buildGraph(vd, code, state.lod, state.ov, state.toggles.ctx, shape);
  } else {
    g = whole = buildGraph(data, computeView(data, spec(), state.toggles, state.relatedLimit), state.lod, state.ov,
      state.toggles.ctx);
  }
  let l;
  try {
    l = await layout(whole);
  } catch (err) {
    if (gen === generation) busy('map', null);
    $('status-text').textContent = '⚠ Layout failed: ' + err;
    return;
  }
  if (gen !== generation) return;
  busy('map', null);
  graph = g;
  codeGraph = gCode;
  viewData = vd;
  if (state.picked && !exists(state.picked)) state.picked = null;
  showSplit(!!gCode);
  map.render(g, gCode ? withLabels(g, l) : l, anchor);
  if (gCode) map2.render(gCode, withLabels(gCode, l), anchor);
  renderTrack();
  renderSummary();
  renderPlan();
  renderView();
}

/** Shows or hides the right pane. The maps fit again when their size changes (ResizeObserver). */
function showSplit(on: boolean) {
  $('pane2').hidden = !on;
  document.querySelector('.stage')!.classList.toggle('split', on);
}

/** The split view is on: a plan is open, the user asked for the compare, and the plan belongs to this branch. */
function splitOn(): boolean {
  return state.split && planBound() && atCountedPlan();
}
/** The open plan is the plan of the checked-out branch, so the branch timeline is its code. */
function planBound(): boolean {
  return !!state.proposal && !!branchData && branchData.proposal?.name === state.proposal;
}
function wholeSpec(d: Data): Spec {
  const w = d.selections.whole;
  return { key: 'whole', from: w.from, to: w.to, label: w.label };
}
let mergeCache: { plan: Data; code: Data; m: Merged } | null = null;
/** The plan and the branch timeline in one set of type ids; built again when either changes. */
function merged(): Merged {
  if (mergeCache?.plan !== data || mergeCache?.code !== branchData) mergeCache = { plan: data!, code: branchData!, m: merge(data!, branchData!) };
  return mergeCache.m;
}

/** Resolves after the browser paints the next frame (or after 50 ms in a hidden tab, where frames wait). */
function nextFrame(): Promise<void> {
  return new Promise(resolve => {
    const fallback = setTimeout(resolve, 50);
    requestAnimationFrame(() => { clearTimeout(fallback); setTimeout(resolve, 0); });
  });
}

/** What the UI waits for now: reason → label text. Each task sets and clears only its own reason. */
const busyReasons = new Map<string, string>();
let busyTimer = 0;
/**
 * The "Loading…" label on the map. It shows when a reason has waited longer than 150 ms, and hides when no reason is
 * left. text null clears the reason. A plan load names itself in the label.
 */
function busy(reason: 'map' | 'plan', text: string | null) {
  if (text === null) busyReasons.delete(reason); else busyReasons.set(reason, text);
  const el = $('busy');
  if (!busyReasons.size) {
    clearTimeout(busyTimer);
    busyTimer = 0;
    el.hidden = true;
    return;
  }
  el.textContent = busyReasons.get('plan') ?? busyReasons.get('map')!;
  if (el.hidden && !busyTimer) {
    busyTimer = window.setTimeout(() => { busyTimer = 0; el.hidden = !busyReasons.size; }, 150);
  }
}

function exists(p: NonNullable<Picked>): boolean {
  return [graph, codeGraph].some(g => !!g && has(g, p));
}
function has(g: Graph, p: NonNullable<Picked>): boolean {
  if (p.kind === 'mod') return g.mods.has(p.id);
  if (p.kind === 'pkg') return g.pkgs.has(p.id) && g.pkgs.get(p.id)!.visible;
  if (p.kind === 'class') return g.classes.has(p.id);
  return g.edges.some(e => e.id === p.id);
}
/** The graph that the details panel describes: the pane of the last pick, else the other pane when only it has it. */
function pickedGraph(p: NonNullable<Picked>): Graph | null {
  const order = pickedPane === 'code' ? [codeGraph, graph] : [graph, codeGraph];
  return order.find(g => g && has(g, p)) ?? graph;
}

function togglePkg(id: string) {
  state.ov.pkg.set(id, !graph?.open.has(id));
  state.picked = { kind: 'pkg', id };
  void update(id);
}
function toggleMod(id: string) {
  state.ov.mod.set(id, !!graph?.modClosed.has(id));
  state.picked = { kind: 'mod', id };
  void update(id);
}
function pick(p: Picked) {
  state.picked = p;
  map.applyPicked();
  map2.applyPicked();
  renderDetails();
  writeHash();
}
function focusClass(id: string) {
  const g = [graph, codeGraph].find(x => x?.classes.has(id));
  const c = g?.classes.get(id);
  if (!c || !g) return;
  state.picked = { kind: 'class', id };
  if (g === codeGraph && !graph?.classes.has(id)) pickedPane = 'code';
  if (!g.open.has(c.pkg.id)) {
    state.ov.mod.set('M:' + c.pkg.module, true);
    state.ov.pkg.set(c.pkg.id, true);
    void update(g.modClosed.has('M:' + c.pkg.module) ? 'M:' + c.pkg.module : c.pkg.id);
  } else pick(state.picked);
}

// ---------------------------------------------------------------- timeline

function buildTrack() {
  const d = data!;
  $('prs').innerHTML = d.prs.map(p => {
    const ticks: string[] = [];
    for (let i = p.firstPos; i <= p.lastPos; i++) {
      const c = d.positions[i];
      ticks.push(`<span class="tick k-${c.kind}" data-pos="${i}" title="${esc(posLabel(c))}"></span>`);
    }
    const local = p.kind !== 'pr';
    const title = local ? `${p.title} · not on GitHub · ${p.headRefName}` : p.title;
    return (p.linear === false ? `<div class="brk" title="#${p.number} is not restacked on the PR below it"></div>` : '')
      + `<div class="seg${local ? ' local' : ''}" data-pr="${p.number}" style="flex-grow:${Math.max(1, p.lastPos - p.firstPos + 1)}">`
      + `<span class="num" title="${esc(title)}">${segName(p.number)}</span><div class="ticks">${ticks.join('')}</div></div>`;
  }).join('') + (d.proposal && hasPlanPos() ? `<div class="seg plan" title="${esc(d.proposal.title)}"><span class="num"></span>`
    + `<div class="ticks">${d.proposal.versions.map(v => `<span class="tick k-proposal" data-pos="${planPos(v.number)}" title="${
      esc(`v${v.number} · ${v.note}${v.number === d.proposal!.counted ? ' · counts' : ''}`)}"></span>`).join('')}</div></div>` : '')
    + (d.prs.length > 1 ? `<button type="button" class="whole">${esc(d.selections.whole?.label ?? 'Whole stack')}</button>` : '');
}

function renderTrack() {
  if (!data) return;
  const pr = prByNumber(state.pr);
  document.querySelectorAll<HTMLElement>('#prs .seg').forEach(s => s.classList.toggle('cur', !!pr && +s.dataset.pr! === pr.number));
  const plan = state.plan;
  document.querySelector('#prs .whole')?.classList.toggle('cur', !pr && !plan);
  document.querySelector('#prs .plan')?.classList.toggle('cur', plan);
  const n = plan ? versionAt(state.pos) : 0;
  const planNum = document.querySelector('#prs .plan .num');
  if (planNum) planNum.textContent = `Plan v${plan ? n : data.proposal!.counted}`;
  const lo = plan ? (planMode() === 'commit' ? state.pos : firstPlanPos()) : !pr ? 1 : state.mode === 'commit' ? state.pos : pr.firstPos;
  const hi = plan || pr ? state.pos : lastPos();
  document.querySelectorAll<HTMLElement>('#prs .tick').forEach(t => {
    const p = +t.dataset.pos!;
    t.classList.toggle('in', p >= lo && p <= hi);
    t.classList.toggle('at', (!!pr || plan) && p === state.pos);
  });
  const caret = '<span class="caret">▸</span>';
  if (plan) {
    const counted = data.proposal!.counted;
    $('timeline-info').innerHTML = `${caret}<b>Plan v${n}</b>`
      + (planMode() === 'commit' ? ` · changes from v${n - 1}` : '')
      + (n !== counted ? ` · v${counted} counts` : '') + ` · ${esc(data.proposal!.title)}`;
  } else if (!pr) {
    const remote = data.prs.filter(p => p.kind === 'pr').length;
    $('timeline-info').innerHTML = `${caret}<b>${esc(data.selections.whole?.label ?? 'Whole stack')}</b>`
      + (remote ? ` · ${remote} PRs` : '') + ` · ${lastPos()} steps`;
  } else {
    const c = data.positions[state.pos];
    $('timeline-info').innerHTML = `${caret}<b>${segName(pr.number)}</b> · step ${state.pos - pr.firstPos + 1} of ${pr.lastPos - pr.firstPos + 1}`
      + (isSnapshot(c) ? ` · ${esc(c.subject)}` : ` · <code>${esc(c.sha.slice(0, 10))}</code> ${esc(c.subject)}`);
  }
  const here = data.positions[state.pos];
  const noPr = !data.prs.some(p => p.kind === 'pr');
  document.querySelectorAll<HTMLButtonElement>('#mode button').forEach(b => {
    if (plan) {
      // The same two buttons: the changes from the version before, or the whole plan of this version.
      b.classList.toggle('cur', b.dataset.mode === planMode());
      b.disabled = b.dataset.mode === 'commit' && n === 1;
      b.textContent = b.dataset.mode === 'commit' ? (n > 1 ? `Changes from v${n - 1}` : 'Changes from the version before') : 'Whole plan';
      return;
    }
    b.classList.toggle('cur', !!pr && b.dataset.mode === state.mode);
    b.disabled = !pr;
    const step = !!here && isSnapshot(here);
    b.textContent = b.dataset.mode === 'commit' ? (step ? 'This step' : 'This commit')
      : pr?.kind === 'worktree' ? 'Uncommitted up to this step'
      : pr?.kind === 'local' ? `${noPr ? 'Branch' : 'Local commits'} up to this commit` : 'PR up to this commit';
  });
  document.querySelectorAll<HTMLButtonElement>('#lod button').forEach(b => {
    b.classList.toggle('cur', b.dataset.lod === state.lod);
    if (b.dataset.lod === 'auto') b.innerHTML = `Auto${graph ? ` <span class="chosen">· ${graph.autoLevel}</span>` : ''}`;
  });
  renderNotes();
}

/** The nearest commit tick to the pointer. */
function positionFromPointer(x: number): number | null {
  let best: number | null = null, bestDistance = Infinity;
  for (const t of document.querySelectorAll<HTMLElement>('#prs .tick')) {
    const r = t.getBoundingClientRect();
    const distance = Math.abs(x - (r.left + r.width / 2));
    if (distance < bestDistance) { bestDistance = distance; best = +t.dataset.pos!; }
  }
  return best;
}

function setupTrack() {
  const track = $('prs');
  // A first click on a PR or commit only selects it. A click on the PR or commit that is already selected opens or
  // closes the commit and PR text. Dragging never opens it.
  let dragging = false, moved = false, clickedCurrent = false;
  let startPos: number | null = null;
  track.addEventListener('pointerdown', e => {
    if (!data) return;
    const target = e.target as HTMLElement;
    if (target.closest('.whole')) {
      if (state.pr === null && !state.plan) setNotesOpen(!notesOpen); else go(null);
      return;
    }
    if (target.closest('.plan .num')) {
      if (state.plan) setNotesOpen(!notesOpen); else goPlan();
      return;
    }
    const num = target.closest<HTMLElement>('.num');
    if (num) {
      const pr = prByNumber(+num.parentElement!.dataset.pr!)!;
      if (state.pr === pr.number) setNotesOpen(!notesOpen);
      else go(pr.number, pr.lastPos, 'upto');
      return;
    }
    dragging = true;
    moved = false;
    track.setPointerCapture(e.pointerId);
    startPos = positionFromPointer(e.clientX);
    clickedCurrent = startPos !== null && (state.pr !== null || state.plan) && state.pos === startPos;
    if (startPos !== null) goPos(startPos, state.pr === null && !state.plan ? 'upto' : state.mode);
  });
  track.addEventListener('pointermove', e => {
    if (!dragging || !data) return;
    const pos = positionFromPointer(e.clientX);
    if (pos !== null && pos !== startPos) moved = true;
    if (pos !== null) goPos(pos);
  });
  track.addEventListener('pointerup', () => {
    if (dragging && !moved && clickedCurrent) setNotesOpen(!notesOpen);
    dragging = false;
  });
}

// ---------------------------------------------------------------- commit message and PR description

let notesOpen = hashParams().has('notes')
  || (() => { try { return localStorage.getItem('larch:notes') === 'open'; } catch { return false; } })();

function setNotesOpen(open: boolean) {
  notesOpen = open;
  try { localStorage.setItem('larch:notes', open ? 'open' : 'closed'); } catch { /* storage not available */ }
  renderNotes();
}

function renderNotes() {
  const notes = $('notes');
  $('timeline-info').setAttribute('aria-expanded', String(notesOpen));
  notes.hidden = !notesOpen;
  if (!notesOpen || !data) return;
  notes.innerHTML = flowLine() + notesHtml(data);
  for (const b of notes.querySelectorAll<HTMLButtonElement>('button[data-pr]')) {
    b.addEventListener('click', () => go(+b.dataset.pr!, undefined, 'upto'));
  }
  for (const a of notes.querySelectorAll<HTMLElement>('a[data-flow]')) {
    a.addEventListener('click', ev => { ev.preventDefault(); setView('flow', a.dataset.flow!); });
  }
}

function notesHtml(d: Data): string {
  const pr = prByNumber(state.pr);
  if (state.plan) {
    // The title and the summary come from the version that counts; each version has its own note.
    const pos = d.positions[state.pos], n = versionAt(state.pos), counted = d.proposal!.counted;
    const note = d.proposal!.versions[n - 1]?.note ?? '';
    return `<section><h4>Plan v${n}${n === counted ? '' : ` · v${counted} counts`}</h4><div class="subject">${esc(d.proposal!.title)}</div>`
      + (note ? `<div class="text">${esc(note)}</div>` : '')
      + (pos.body ? `<div class="text">${esc(pos.body)}</div>` : '') + '</section>';
  }
  if (!pr) {
    return '<div class="prlist"><h4>Segments</h4>'
      + d.prs.map(p => `<button type="button" data-pr="${p.number}">${segName(p.number)} ${esc(p.title)}</button>`).join('') + '</div>';
  }
  const pos = d.positions[state.pos];
  if (isSnapshot(pos)) {
    return `<section><h4>${pos.kind === 'live' ? 'Working tree' : 'Snapshot'}</h4>`
      + `<div class="subject">${esc(pos.subject)}</div>`
      + (pos.body ? `<div class="text">Changed Java files since the step before:\n${esc(pos.body)}</div>` : '<div class="empty">No Java files changed.</div>')
      + '</section>' + syncSection();
  }
  const head = `<section><h4>Commit <code>${esc(pos.sha.slice(0, 10))}</code></h4>`
    + `<div class="subject">${esc(pos.subject)}</div>`
    + (pos.body ? `<div class="text">${linkify(pos.body)}</div>` : '<div class="empty">No commit message body.</div>') + '</section>';
  if (pr.kind !== 'pr') return head + syncSection();
  return head + `<section><h4>${link(pr.url, `PR #${pr.number}`)}</h4>`
    + `<div class="subject">${esc(pr.title)}</div>`
    + (pr.description.trim() ? `<div class="text">${linkify(stripComments(pr.description))}</div>` : '<div class="empty">No PR description.</div>')
    + '</section>';
}

/** "Touches 2 flows: Checkout (steps 2, 3), ..." with at most 3 names. Empty when the selection touches no anchor. */
function flowLine(): string {
  const touched = touchedFlows(data!, spec().key);
  if (!touched.length) return '';
  const names = touched.slice(0, 3).map(({ entry, numbers }) => `<a href="#" data-flow="${esc(entry.flow.id)}">${esc(entry.flow.title)}</a>`
    + ` (step${numbers.length === 1 ? '' : 's'} ${numbers.join(', ')})`);
  return `<div class="flows-line">Touches ${touched.length} flow${touched.length === 1 ? '' : 's'}: ${names.join(', ')}`
    + `${touched.length > 3 ? ` +${touched.length - 3} more` : ''}</div>`;
}

function syncSection(): string {
  const s = data?.sync;
  const title = s?.state === 'remote' ? 'From GitHub' : 'Local checkout';
  return s ? `<section><h4>${title}</h4><div class="text">${esc(s.note)}</div></section>` : '';
}

/** PR templates often have HTML comments. GitHub does not show them, so they are left out here too. */
function stripComments(s: string): string {
  return s.replace(/<!--[\s\S]*?-->/g, '').replace(/\n{3,}/g, '\n\n').trim();
}
/** `html` as a link to `url` when it is an https URL, else `html` alone. */
function link(url: string | undefined, html: string): string {
  const safe = httpsUrl(url);
  return safe ? `<a href="${esc(safe)}" target="_blank" rel="noopener">${html}</a>` : html;
}

// ---------------------------------------------------------------- side panel

function renderSummary() {
  if (!graph || !data) return;
  const v = graph.view;
  const touched = [...graph.classes.values()].filter(c => c.role === 'touched');
  const tpk = new Set(touched.map(c => c.pkg.id)), tmod = new Set(touched.map(c => c.pkg.module));
  const rel = [...graph.classes.values()].filter(c => c.role === 'related').length;
  const ctx = [...graph.classes.values()].filter(c => c.role === 'context').length;
  const hiddenPkgs = [...graph.pkgs.values()].filter(p => !p.visible && p.classes.length).length;
  const s = v.spec;
  const plural = (n: number, w: string, ws = w + 's') => `<b>${n}</b> ${n === 1 ? w : ws}`;
  $('summary').innerHTML = `<h2>Selection</h2>`
    + `<div class="label">${link(s.url, esc(s.label))}</div>`
    + `<div class="stats">${plural(touched.length, 'changed class', 'changed classes')} in ${plural(tpk.size, 'package')}
      and ${plural(tmod.size, 'module')} · ${plural(rel, 'related type')} · ${ctx} context${hiddenPkgs ? ` (${hiddenPkgs} context-only package${hiddenPkgs === 1 ? '' : 's'} hidden)` : ''}</div>`
    + (v.untested ? `<div class="stats">${plural(v.untested, 'changed production class', 'changed production classes')} that these tests do not use directly (hidden)</div>` : '')
    + (v.hiddenRelated ? `<button type="button" class="link" id="more">+${Math.min(RELATED_STEP, v.hiddenRelated)} more related types (${v.hiddenRelated} hidden)</button>` : '');
  $('more')?.addEventListener('click', () => { state.relatedLimit += RELATED_STEP; void update(); });
  const unit = $<HTMLInputElement>('t-unit');
  unit.disabled = v.unitTests === 0;
  $('t-unit-label').textContent = v.unitTests === 0 ? 'Unit tests (none here)' : `Unit tests (${v.unitTests})`;
  unit.parentElement!.classList.toggle('disabled', unit.disabled);
}

/**
 * The Plan section, in the Plan view only: the versions (a click shows that version on the map and lists its items) and,
 * on the plan's branch, Compare with the code: the plan and the code side by side, and the changes the plan does not
 * name.
 */
function renderPlan() {
  const p = data?.proposal, el = $('plan');
  el.hidden = !p || !state.proposal;
  if (!p || !state.proposal || !graph) return;
  const bound = planBound();
  const n = versionAt(state.pos);
  let html = `<h2>Plan</h2><div class="sum">${esc(p.title)}</div>`
    + (bound && !atCountedPlan() ? `<div class="hint">Compare with the code shows the whole plan of v${p.counted}, the version that counts.</div>`
      : bound ? `<label class="compare" title="The plan on the left, the code on the branch now on the right, in one layout">`
      + `<input type="checkbox" id="t-compare"${state.split ? ' checked' : ''}> Compare with the code</label>`
      : proposalList().find(x => x.name === p.name)?.bound
        ? '<div class="hint">The plan alone, on its base.</div>'
        : `<div class="hint">The plan alone, on its base. Compare with the code on branch ${esc(p.branch ?? '?')}.</div>`)
    + `<ul class="clist">${p.versions.slice().reverse().map(v =>
    `<li data-version="${v.number}"${v.number === n ? ' class="cur"' : ''}><span class="nm">v${v.number} · ${esc(v.note)}</span>`
    + `<span class="why">${esc(v.date)}${v.number === p.agreed ? ' · agreed' : v.number === p.counted ? ' · counts' : ''}</span></li>`).join('')}</ul>`;
  const listed = state.listed === n ? p.versions.find(v => v.number === n) : undefined;
  if (listed) {
    const text = (i: ProposalItem) => i.op === 'edge' || i.op === 'unedge'
      ? `${i.op} ${esc(i.from ?? '')} → ${esc(i.to ?? '')} <span class="why">${esc(i.kind ?? '')}</span>`
      : `${i.op} ${esc(i.type ?? '')}`;
    html += `<div class="lbl block">Version ${listed.number}</div><div class="sum">${esc(listed.note)}</div>`
      + `<ul class="elist">${listed.items.map(i => `<li>${text(i)}</li>`).join('')}</ul>`;
  }
  const compare = splitOn() ? branchData!.proposal!.compare.whole : undefined;
  if (compare) html += compareHtml(compare, branchData!);
  el.innerHTML = html;
  $('t-compare')?.addEventListener('change', e => {
    state.split = (e.target as HTMLInputElement).checked;
    resetMaps();
    void update();
  });
  // A click shows that version on the map and lists its items; a second click hides the list.
  el.querySelectorAll<HTMLElement>('[data-version]').forEach(li => li.addEventListener('click', () => {
    const v = +li.dataset.version!;
    state.listed = state.listed === v && v === n ? null : v;
    if (v === n) renderPlan(); else goVersion(planPos(v));
  }));
  el.querySelectorAll<HTMLElement>('[data-cls]').forEach(li => li.addEventListener('click', () => focusClass(li.dataset.cls!)));
}

/** All proposals, in list order: this branch first, then branches that exist, then the rest. */
const proposalList = (): ProposalSummary[] => (branchData ?? data)?.proposals ?? [];

/**
 * The Plan view: the proposal {@code name}, else the open one, else the first in the list. A plan always shows alone,
 * drawn on its own base, on every branch; the Map with Compare with plan shows the progress.
 */
function openPlan(name?: string) {
  pendingPlan = null;
  const list = proposalList();
  const s = list.find(x => x.name === (name ?? data?.proposal?.name)) ?? list[0];
  if (!s) return;
  state.view = 'map';
  void openProposal(s.name);
}

/**
 * Opens a plan: its own timeline, drawn on its base (GET /api/proposal). It shows the version that counts, whole, or
 * the version and mode of {@code at} (from the hash of the first load).
 */
async function openProposal(name: string, at?: { v: number; commit: boolean }) {
  pendingPlan = name;
  renderControls();
  busy('plan', 'Loading plan…');
  let next: Data;
  try {
    next = await fetchProposal(name);
  } catch (err) {
    if (pendingPlan !== name) return;
    pendingPlan = null;
    busy('plan', null);
    renderControls();
    $('status-text').textContent = 'Cannot open the proposal: ' + (err instanceof Error ? err.message : err);
    return;
  }
  if (pendingPlan !== name) return; // another click came meanwhile
  pendingPlan = null;
  busy('plan', null);
  if (!state.proposal) branchData = data;
  data = next;
  const v = at?.v ?? 0;
  Object.assign(state, { proposal: name, plan: true, pr: null, view: 'map', listed: null, picked: null,
    mode: at?.commit ? 'commit' : 'upto' });
  state.pos = v >= 1 && v <= next.proposal!.versions.length ? planPos(v) : planPos();
  resetView();
  await update();
}

/**
 * A live update came while the plan {@code name} is open. A new version or note of it changes the working tree too, so
 * ask the server again: it answers 304 when the plan is the same, and the cached map needs no new drawing.
 */
async function reloadPlan(name: string) {
  let next: Data;
  try {
    next = await fetchProposal(name);
  } catch {
    return; // the open plan stays; Map and Plan show the problem
  }
  if (state.proposal !== name || pendingPlan !== null || next === data) return;
  const shown = versionAt(state.pos), followCounted = state.pos === planPos();
  data = next;
  state.pos = followCounted ? planPos() : planPos(Math.min(shown, next.proposal!.versions.length));
  if (!next.proposal?.versions.some(v => v.number === state.listed)) state.listed = null;
  buildTrack();
  await update();
}

/** The proposal that is loading (the Plan button shows as chosen meanwhile); null when none is. */
let pendingPlan: string | null = null;
/**
 * The planned maps opened last, most recent last, with the stamp (ETag) of the proposal files. The server answers 304
 * while the stamp is the same, so a cached map is never stale and costs only a small request.
 */
const planCache = new Map<string, { stamp: string; data: Data }>();
const planFetches = new Map<string, Promise<Data>>();
const PLAN_CACHE_SIZE = 5;

/** A planned map: from the cache when the server says the proposal has not changed, else built by the server. */
function fetchProposal(name: string): Promise<Data> {
  let fetching = planFetches.get(name);
  if (fetching) return fetching;
  fetching = (async () => {
    const hit = planCache.get(name);
    const response = await fetch('/api/proposal?name=' + encodeURIComponent(name),
      { cache: 'no-store', headers: hit ? { 'If-None-Match': hit.stamp } : {} });
    let entry = hit;
    if (response.status !== 304 || !hit) {
      if (!response.ok) throw new Error(await response.text());
      const d: Data = await response.json();
      d.flows ??= [];
      entry = { stamp: response.headers.get('ETag') ?? '', data: d };
    }
    planCache.delete(name);
    planCache.set(name, entry!);
    while (planCache.size > PLAN_CACHE_SIZE) planCache.delete(planCache.keys().next().value!);
    return entry!.data;
  })().finally(() => planFetches.delete(name));
  planFetches.set(name, fetching);
  return fetching;
}

/** Fetches the proposal that Plan opens first, in the background, so the first click is quick. */
function prefetchPlan() {
  const first = proposalList()[0];
  if (hashParams().has('noprefetch') || !first || planCache.has(first.name)) return;
  setTimeout(() => { fetchProposal(first.name).catch(() => {}); }, 1000);
}

/** Back to the branch timeline, with the live updates that came meanwhile. */
function backToBranch() {
  if (!branchData) return;
  data = branchData;
  branchData = null;
  Object.assign(state, { proposal: null, plan: false, pr: null, listed: null, picked: null });
  state.pos = lastPos();
  resetView();
  void update();
}

function resetView() {
  state.ov.pkg.clear();
  state.ov.mod.clear();
  syncToggles();
  resetMaps();
  buildTrack();
}

/**
 * The compare in the Plan part: the counts, then the changes that are not planned. Those not connected to the plan
 * (no edge with a planned type) come first: they are the surprises. The others say which item they follow from.
 */
function compareHtml(compare: ProposalCompare, d: Data): string {
  const { types, edges } = compare.notPlanned;
  const links = compare.notPlanned.links ?? [];
  const m = merged();
  const shownId = (id: number) => { const c = 'C:' + m.typeOf(id).id; return codeGraph?.classes.has(c) ? c : undefined; };
  const name = (id: number) => esc(d.types[id].name);
  const how = (l: ProposalLink) => `${l.out ? (l.past ? 'used' : 'uses') : (l.past ? 'was used by' : 'used by')} ${name(l.type)} · ${esc(l.item)}`;
  const typeRows = (rows: [number, ProposalLink | null][]) => `<ul class="clist">${rows.map(([id, l]) => {
    const c = shownId(id);
    const why = [l ? how(l) : '', c ? '' : 'not on the map'].filter(Boolean).join(' · ');
    return `<li${c ? ` data-cls="${esc(c)}"` : ''} title="${esc(d.types[id].fqn)}"><span class="nm">${name(id)}</span>`
      + `<span class="why">${why}</span></li>`;
  }).join('')}</ul>`;
  const edgeRows = (rows: typeof edges) => `<ul class="elist">${rows.map(e => `<li><span class="ek e-${e.op === 'edge' ? 'added' : 'removed'}"></span>`
    + `${name(e.source)} → ${name(e.target)} <span class="why">${esc(e.kind)}${e.item ? ' · ' + esc(e.item) : ''}</span></li>`).join('')}</ul>`;
  const rows: [number, ProposalLink | null][] = types.map((id, i) => [id, links[i] ?? null]);
  const looseTypes = rows.filter(([, l]) => !l), linkedTypes = rows.filter(([, l]) => l);
  const looseEdges = edges.filter(e => !e.item), linkedEdges = edges.filter(e => e.item);
  const loose = looseTypes.length + looseEdges.length, linked = linkedTypes.length + linkedEdges.length;
  // Changed, not planned: those not connected by name; those that follow from the plan folded, as there are many.
  const changed: [number, ProposalLink | null][] = (compare.notPlanned.changed ?? [])
    .map((id, i) => [id, compare.notPlanned.changedLinks?.[i] ?? null]);
  const looseChanged = changed.filter(([, l]) => !l), linkedChanged = changed.filter(([, l]) => l);
  return `<div class="sum">As planned ${compare.asPlanned.length} · Not done ${compare.notDone.length}</div>`
    + `<div class="lbl block notplanned">Not planned <span class="np-count">${types.length + edges.length}</span></div>`
    + `<div class="hint">A planned edge that is missing can be a resolver miss.</div>`
    + (loose ? `<div class="lbl block">Not connected to the plan (${loose})</div>${typeRows(looseTypes)}${edgeRows(looseEdges)}` : '')
    + (linked ? `<div class="lbl block">Follows from the plan (${linked})</div>${typeRows(linkedTypes)}${edgeRows(linkedEdges)}` : '')
    + (changed.length ? `<div class="lbl block changed">Changed, not planned <span class="ch-count">${changed.length}</span></div>`
      + `<div class="hint">Signature or body changes in classes that no item names.</div>`
      + (looseChanged.length ? `<div class="lbl block">Not connected to the plan (${looseChanged.length})</div>${typeRows(looseChanged)}` : '')
      + (linkedChanged.length ? `<details class="fold"><summary>Follows from the plan (${linkedChanged.length})</summary>${typeRows(linkedChanged)}</details>` : '')
      : '');
}

const chip = (c: ClassNode) => `<span class="chip k-${c.key}${c.t.test ? ' test' : ''}"></span>`;
function typeLink(t: TypeInfo): string {
  const inView = [graph, codeGraph].some(g => g && [...g.classes.values()].some(c => c.t.id === t.id && c.role !== 'ghost'));
  return inView ? `<a href="#" data-type="${t.id}">${esc(t.name)}</a>` : `<span title="${esc(t.fqn)}">${esc(t.name)}</span>`;
}
const edgeWhy = (x: ClassEdge) => x.change === 'moved' ? 'type moved'
  : [x.change === 'same' ? '' : x.change, ...kindNames(x.bits)].filter(Boolean).join(', ') + (x.muted ? ' (refactoring move)' : '');

function renderDetails() {
  const el = $('details');
  if (state.view === 'flow') { renderStepDetails(el); return; }
  const p = state.picked;
  const g = p ? pickedGraph(p) : graph, d = viewData;
  if (!p || !g || !d) {
    el.innerHTML = `<h2>Details</h2><div class="hint">Click a module or package to open it, a class to inspect it, or an
      arrow to list the class dependencies behind it.</div>`;
    return;
  }
  let html = '<h2>Details</h2>';
  // In the split view, the history lines describe the plan timeline, so the code pane leaves them out.
  const pane = codeGraph ? (g === codeGraph ? 'Code now · ' : 'Plan · ') : '';
  const history = g !== codeGraph;
  if (p.kind === 'mod') {
    const m = g.mods.get(p.id)!;
    html += `<div class="kicker">${pane}Module</div><h3>${esc(m.short)}</h3><div class="fqn">${esc(d.modules[m.mi])}</div>
      <div class="sum">${esc(summaryText(m.counts))}</div>
      <ul class="clist">${m.pkgs.map(pk => `<li data-pkg="${esc(pk.id)}"><span class="chip k-${pk.role === 'touched' ? 'BODY' : pk.role === 'related' ? 'NEWLY_USED' : 'context'}"></span>
        <span class="nm">${esc(pk.short)}</span><span class="why">${esc(summaryText(pk.counts).split(' · ').slice(0, 2).join(' · '))}</span></li>`).join('')}</ul>
      <button type="button" class="link" data-act="mod">${g.modClosed.has(m.id) ? 'Open the module' : 'Collapse the module'}</button>`;
  } else if (p.kind === 'pkg') {
    const pk = g.pkgs.get(p.id)!;
    const ids = new Set([pk.id, ...pk.classes.map(c => c.id)]);
    const out = g.edges.filter(e => ids.has(e.source)).length, inn = g.edges.filter(e => ids.has(e.target)).length;
    const internal = pk.internal.length;
    html += `<div class="kicker">${pane}Package · ${esc(moduleName(d, pk.module).short)}</div>
      <h3>${esc(pk.short)}</h3><div class="fqn">${esc(pk.name)}</div>
      <div class="sum">${esc(summaryText(pk.counts))}</div>
      <div class="deps">${out} outgoing · ${inn} incoming arrow${inn === 1 ? '' : 's'}${internal ? ` · ${internal} dependenc${internal === 1 ? 'y' : 'ies'} inside` : ''}</div>
      <ul class="clist">${pk.classes.map(c => `<li data-cls="${esc(c.id)}">${chip(c)}<span class="nm">${esc(c.t.name)}</span><span class="why">${esc(describeShort(c))}</span></li>`).join('')}</ul>
      <button type="button" class="link" data-act="pkg">${g.open.has(pk.id) ? 'Close the package' : 'Open the package'}</button>`;
  } else if (p.kind === 'class') {
    const c = g.classes.get(p.id)!;
    const s = g.view.spec;
    const prs = history ? prsTouching(d, c.t.id) : [];
    const gone = c.role === 'ghost' || c.change === 'REMOVED';
    const cr = creations(d, c.t.id, gone ? s.from : s.to);
    const list = (ts: TypeInfo[]) => ts.length ? ts.map(typeLink).join(', ') : '<span class="none">nothing</span>';
    html += `<div class="kicker">${pane}${esc(c.t.kind)}${c.t.test ? ' · test' : ''} · ${esc(c.pkg.short)}</div>
      <h3>${chip(c)} ${esc(c.t.name)}</h3><div class="fqn">${esc(c.t.fqn)}</div>
      <div class="sum">${esc(describeClass(c))}</div>`
      + (history ? `<div class="line"><span class="lbl">Created by</span> ${list(cr.createdBy)}</div>
      <div class="line"><span class="lbl">Creates</span> ${list(cr.creates)}</div>` : '');
    if (prs.length) html += `<div class="line"><span class="lbl">Touched in</span> ${prs.map(n => `<a href="#" data-pr="${n}" class="prchip${n === state.pr ? ' cur' : ''}">${segName(n)}</a>`).join(' ')}</div>`;
    if (c.members?.length) html += `<div class="lbl block">Changed members</div><div class="members">${c.members.slice(0, 24).map(esc).join(', ')}${c.members.length > 24 ? ` … +${c.members.length - 24}` : ''}</div>`;
    if (c.startedBy?.length) html += `<div class="line"><span class="lbl">Started being used by</span> ${c.startedBy.map(typeLink).join(', ')}</div>`;
    if (c.stoppedBy?.length) html += `<div class="line"><span class="lbl">No longer used by</span> ${c.stoppedBy.map(typeLink).join(', ')}</div>`;
    const deps = g.classEdges.filter(e => e.s === c.id || e.t === c.id);
    if (deps.length) {
      html += `<div class="lbl block">Dependencies in view</div><ul class="elist">${deps.slice(0, 40).map(e => {
        const other = g.classes.get(e.s === c.id ? e.t : e.s)!;
        return `<li><span class="ek e-${e.change}${e.muted ? ' e-muted' : ''}"></span>${e.s === c.id ? '→' : '←'} ${typeLink(other.t)}
          <span class="why">${esc(edgeWhy(e))}</span></li>`;
      }).join('')}</ul>`;
    }
  } else {
    const e = g.edges.find(x => x.id === p.id)!;
    const order = ['added', 'removed', 'moved', 'same'];
    const rows = e.items.slice().sort((a, b) => order.indexOf(a.change) - order.indexOf(b.change));
    html += `<div class="kicker">${pane}Dependency</div><h3>${esc(nameOf(g, e.source))} → ${esc(nameOf(g, e.target))}</h3>
      <div class="sum">${esc(edgeCountText(e))}</div>
      <ul class="elist">${rows.map(x => `<li><span class="ek e-${x.change}${x.muted ? ' e-muted' : ''}"></span>
        ${typeLink(g.classes.get(x.s)!.t)} → ${typeLink(g.classes.get(x.t)!.t)} <span class="why">${esc(edgeWhy(x))}</span></li>`).join('')}</ul>`;
  }
  el.innerHTML = html;
  el.querySelectorAll<HTMLElement>('[data-cls]').forEach(li => li.addEventListener('click', () => focusClass(li.dataset.cls!)));
  el.querySelectorAll<HTMLElement>('[data-pkg]').forEach(li => li.addEventListener('click', () => {
    const pk = g.pkgs.get(li.dataset.pkg!)!;
    state.ov.mod.set('M:' + pk.module, true);
    state.picked = { kind: 'pkg', id: pk.id };
    void update('M:' + pk.module);
  }));
  el.querySelectorAll<HTMLElement>('a[data-type]').forEach(a => a.addEventListener('click', ev => {
    ev.preventDefault();
    const c = [g, graph, codeGraph].flatMap(x => x ? [...x.classes.values()] : [])
      .find(x => x.t.id === +a.dataset.type! && x.role !== 'ghost');
    if (c) focusClass(c.id);
  }));
  el.querySelectorAll<HTMLElement>('a[data-pr]').forEach(a => a.addEventListener('click', ev => {
    ev.preventDefault();
    go(+a.dataset.pr!, undefined, 'upto');
  }));
  el.querySelector('[data-act="mod"]')?.addEventListener('click', () => toggleMod(p.id));
  el.querySelector('[data-act="pkg"]')?.addEventListener('click', () => togglePkg(p.id));
  el.querySelectorAll('.clist li').forEach(li => li.classList.toggle('cur', (li as HTMLElement).dataset.cls === p.id));
}

// ---------------------------------------------------------------- the Flow tab

const flowEntry = () => data?.flows.find(f => f.flow.id === state.flow);

/** The flows in picker order: those that the selection touches first. */
function flowChoices(): FlowEntry[] {
  const touched = touchedFlows(data!, spec().key).map(x => x.entry);
  return [...touched, ...data!.flows.filter(f => !touched.includes(f))];
}

/** The steps of a flow on the chosen path (or the default path), with the marks of the selection. */
function flowViews(entry: FlowEntry, path = state.path): StepView[] {
  const s = spec();
  return stepViews(entry, currentPath(entry, path)?.id ?? '', s.key, s.to);
}

function setView(view: ViewName, flow = state.flow) {
  if (flow !== state.flow) { state.step = null; state.path = null; }
  state.view = view;
  state.flow = flow;
  if (view === 'flow' && !flowEntry()) state.flow = flowChoices()[0]?.flow.id ?? null;
  renderView();
  writeHash();
}

/**
 * Shows the map, the Flow tab or a plan. The Map | Flow | Plan control shows only when the timeline has a flow or a
 * proposal; Flow and Plan show only when there is one. The proposal picker shows only in the Plan view, with two or more.
 */
function renderView() {
  if (!data) return;
  if (!data.flows.length) state.view = 'map';
  renderControls();
  const flow = state.view === 'flow';
  document.body.classList.toggle('flow-view', flow);
  $('flowview').hidden = !flow;
  if (flow) renderFlow();
  renderDetails();
}

/** The Map | Flow | Plan control and the proposal picker. Cheap, so a click shows before the work. */
function renderControls() {
  if (!data) return;
  const list = proposalList(), flows = (branchData ?? data).flows.length > 0;
  $('view').hidden = !flows && !list.length;
  const cur = pendingPlan || state.plan ? 'plan' : state.view;
  document.querySelectorAll<HTMLButtonElement>('#view button').forEach(b => {
    b.classList.toggle('cur', b.dataset.view === cur);
    if (b.dataset.view === 'flow') b.hidden = !flows;
    if (b.dataset.view === 'plan') b.hidden = !list.length;
  });
  const pick = $<HTMLSelectElement>('plan-pick');
  pick.hidden = !(pendingPlan || state.plan) || list.length < 2;
  if (!pick.hidden) {
    pick.innerHTML = list.map(s => `<option value="${esc(s.name)}">${esc(s.title)} · `
      + `${s.bound ? 'this branch' : s.branchExists ? esc(s.branch ?? '') : 'no branch'}</option>`).join('');
    pick.value = pendingPlan ?? data.proposal?.name ?? '';
  }
}

function renderFlow() {
  const entry = flowEntry();
  if (!entry || !data) return;
  const choices = flowChoices();
  const picker = $<HTMLSelectElement>('flow-pick');
  picker.innerHTML = choices.map(f => {
    const views = flowViews(f, null);
    const touched = views.filter(v => v.branch).length, drifted = views.filter(v => v.drift).length;
    const info = [touched ? `touches ${touched} step${touched === 1 ? '' : 's'}` : '',
      drifted ? `⚑ ${drifted} step${drifted === 1 ? '' : 's'} drifted` : '', views.some(v => [...v.resolved.values()].includes(null)) ? 'anchor missing' : ''];
    return `<option value="${esc(f.flow.id)}">${esc([f.flow.title, ...info.filter(Boolean)].join(' · '))}</option>`;
  }).join('');
  picker.value = entry.flow.id;
  const paths = entry.flow.paths;
  const cur = currentPath(entry, state.path);
  const pathCtl = $('flow-path');
  pathCtl.hidden = paths.length < 2;
  pathCtl.innerHTML = paths.map(p => `<button type="button" data-path="${esc(p.id)}"${p === cur ? ' class="cur"' : ''}>${esc(p.label)}</button>`).join('');
  $('flow-checked').textContent = `Checked at ${entry.flow.checkedAt.slice(0, 10)}`;
  drawFlow($('flow-canvas'), entry, flowViews(entry), state.step, id => {
    state.step = id;
    renderFlow();
    renderDetails();
  });
}

function renderStepDetails(el: HTMLElement) {
  const entry = flowEntry();
  const v = entry && flowViews(entry).find(x => x.step.id === state.step);
  if (!entry || !v) {
    el.innerHTML = `<h2>Details</h2><div class="hint">Click a step to see its anchors and history.
      Marks: <span class="chip branch"></span> changed by the selection, ★ an anchor file is new, ✎ commits on the
      anchor files, ⚑ commits since the flow was checked, anchor missing.</div>`;
    return;
  }
  const lane = entry.flow.lanes.find(l => l.id === v.step.lane);
  const kind = v.step.kind === 'decision' ? ` · decision${v.step.when ? `, ${esc(v.step.when)}` : ''}` : '';
  const marks = markTexts(v);
  const name = (fqn: string) => fqn.slice(fqn.lastIndexOf('.') + 1);
  el.innerHTML = `<h2>Details</h2><div class="kicker">Step ${v.step.number} · ${esc(lane?.name ?? v.step.lane)}${kind}</div>
    <h3>${v.branch ? '<span class="chip branch"></span>' : ''}${esc(v.title)}</h3>
    <div class="sum">${esc(v.description)}</div>
    ${v.branch || marks.length ? `<div class="line">${[v.branch ? 'Changed by the selection' : '', ...marks.map(m => `<span class="${m.cls}" title="${esc(m.title)}">${esc(m.text)}</span>`)].filter(Boolean).join(' · ')}</div>` : ''}
    <div class="lbl block">Anchors</div>
    <ul class="alist">${v.anchors.map(a => `<li title="${esc(a.fqn)}"><span class="nm">${esc(name(a.fqn))}</span>`
      + `<span class="why">${v.resolved.get(a) === null ? '<span class="m-missing">missing</span> · ' : ''}${esc(a.role)}</span></li>`).join('')}</ul>
    <div class="lbl block">History</div>
    ${v.history.length ? `<ul class="hlist">${v.history.map(c => `<li><span class="date">${esc(c.date)}</span> <code>${esc(c.sha.slice(0, 7))}</code>`
      + ` ${esc(c.subject)}${c.new ? ' <span class="m-new" title="Added an anchor file">★</span>' : ''}</li>`).join('')}</ul>`
      : '<div class="none">No commits in the history window.</div>'}
    <button type="button" class="link" data-act="map">Show on map</button>`;
  el.querySelector('[data-act="map"]')!.addEventListener('click', () => showOnMap(v));
}

/** The map at class level, with the packages of the step's anchors open and the first anchor selected. */
function showOnMap(v: StepView) {
  const d = data!;
  state.lod = 'classes';
  state.ov.pkg.clear(); state.ov.mod.clear();
  const g = buildGraph(d, computeView(data!, spec(), state.toggles, state.relatedLimit), state.lod, state.ov, state.toggles.ctx);
  const shown = [...v.resolved.values()].map(t => g.classes.get('C:' + t))
    .filter((c): c is ClassNode => !!c?.pkg.visible);
  for (const c of shown) {
    state.ov.mod.set('M:' + c.pkg.module, true);
    state.ov.pkg.set(c.pkg.id, true);
  }
  state.picked = shown.length ? { kind: 'class', id: shown[0].id } : null;
  state.view = 'map';
  resetMaps();
  renderView();
  void update();
}

// ---------------------------------------------------------------- the URL hash: #pr=102&c=4&mode=commit&lod=classes

const KEEP = ['nolive', 'noanim', 'noprefetch', 'notes'];
/** The name of a package box in the hash. The box of the tests of a package (test view) gets the suffix ~tests. */
function pkgHashName(id: string): string {
  const test = id.endsWith('|T');
  const name = id.slice(id.indexOf('|') + 1).replace(/\|T$/, ''), mi = +id.slice(2, id.indexOf('|'));
  const all = graph ? [...graph.pkgs.values()] : [];
  const base = all.filter(p => p.name === name && p.test === test).length > 1 ? moduleName(data!, mi).short + ':' + name : name;
  return base + (test ? '~tests' : '');
}
function writeHash() {
  if (!data) return;
  const old = hashParams();
  const parts: string[] = [];
  if (state.plan) {
    parts.push('plan');
    if (state.pos !== planPos()) parts.push('v=' + versionAt(state.pos));
    if (planMode() === 'commit') parts.push('mode=commit');
  } else if (state.pr === null) parts.push('whole');
  else {
    parts.push('pr=' + state.pr, 'c=' + state.pos);
    if (state.mode === 'commit') parts.push('mode=commit');
  }
  if (state.lod !== 'auto') parts.push('lod=' + state.lod);
  const list = (m: Map<string, boolean>, v: boolean) => [...m].filter(([, x]) => x === v).map(([k]) => k);
  const modShort = (id: string) => moduleName(data!, +id.slice(2)).short;
  const add = (k: string, xs: string[]) => { if (xs.length) parts.push(k + '=' + xs.join(',')); };
  add('open', list(state.ov.pkg, true).map(pkgHashName));
  add('closed', list(state.ov.pkg, false).map(pkgHashName));
  add('mopen', list(state.ov.mod, true).map(modShort));
  add('mclosed', list(state.ov.mod, false).map(modShort));
  if (state.toggles.testView) parts.push('persp=tests');
  // The keys of both views, so that a reload restores the checkboxes of the view that is not shown as well.
  if (!state.toggles.prod) parts.push('prod=0');
  if (!state.toggles.unit) parts.push('unit=0');
  if (state.toggles.test) parts.push('tests=1');
  if (state.toggles.ctx) parts.push('ctx=1');
  if (splitOn()) parts.push('compare');
  if (state.view === 'flow' && state.flow) parts.push('view=flow', 'flow=' + encodeURIComponent(state.flow));
  if (state.proposal) parts.push('proposal=' + encodeURIComponent(state.proposal));
  for (const k of KEEP) if (old.has(k)) parts.push(k);
  const h = '#' + parts.join('&');
  if (h !== location.hash) history.replaceState(null, '', h);
}

/** Reads the selection from the hash. Package and module names are resolved after a first build. */
function applyHash() {
  const d = data!;
  const h = hashParams();
  let pr: PrInfo | undefined = h.has('pr') ? prByNumber(+h.get('pr')!) : undefined;
  const c = h.has('c') ? +h.get('c')! : h.has('to') ? +h.get('to')! : undefined;
  if (!pr && !h.has('whole')) {
    if (c !== undefined && c >= 1 && c <= lastPos()) pr = prAt(d, c);
    else if (d.prs.length === 1 || !h.has('whole')) pr = d.prs[0];
  }
  state.pr = pr ? pr.number : null;
  state.pos = pr ? Math.min(Math.max(c ?? pr.lastPos, pr.firstPos), pr.lastPos) : lastPos();
  state.mode = h.get('mode') === 'commit' ? 'commit' : 'upto';
  state.plan = h.has('plan') && hasPlanPos();
  if (state.plan) {
    const v = +(h.get('v') ?? 0);
    state.pr = null;
    state.pos = v >= 1 && v <= data!.proposal!.versions.length ? planPos(v) : planPos();
  }
  state.view = h.get('view') === 'flow' ? 'flow' : 'map';
  state.flow = h.get('flow');
  state.path = null;
  state.step = null;
  if (state.view === 'flow' && !flowEntry()) state.flow = flowChoices()[0]?.flow.id ?? null;
  const lod = h.get('lod');
  state.lod = lod === 'modules' || lod === 'packages' || lod === 'classes' ? lod : 'auto';
  Object.assign(state.toggles, { testView: h.get('persp') === 'tests', prod: h.get('prod') !== '0', unit: h.get('unit') !== '0', test: h.get('tests') === '1', ctx: h.get('ctx') === '1' });
  state.split = h.has('compare');
  syncToggles();
  state.ov.pkg.clear(); state.ov.mod.clear();
  const names = (k: string) => (h.get(k) ?? '').split(',').filter(Boolean);
  if (['open', 'closed', 'mopen', 'mclosed'].some(k => h.has(k))) {
    const view = computeView(data!, spec(), state.toggles, state.relatedLimit);
    const g = buildGraph(d, view, state.lod, state.ov, state.toggles.ctx);
    // A name with the suffix ~tests names only the box of the tests of a package, a name without it only the other box.
    const matches = (p: { name: string; short: string; module: number; test: boolean }, w: string) => {
      if (w.endsWith('~tests') !== p.test) return false;
      const n = w.replace(/~tests$/, ''), short = p.short.replace(/ · tests$/, '');
      return n === p.name || n === short || n === moduleName(d, p.module).short + ':' + p.name;
    };
    const openAll = names('open').includes('all');
    for (const p of g.pkgs.values()) {
      if (openAll || names('open').some(w => matches(p, w))) { state.ov.pkg.set(p.id, true); state.ov.mod.set('M:' + p.module, true); }
      if (names('closed').some(w => matches(p, w))) state.ov.pkg.set(p.id, false);
    }
    for (const m of g.mods.values()) {
      if (names('mopen').includes(m.short)) state.ov.mod.set(m.id, true);
      if (names('mclosed').includes(m.short)) state.ov.mod.set(m.id, false);
    }
    const first = [...state.ov.pkg].find(([, v]) => v)?.[0];
    state.picked = first ? { kind: 'pkg', id: first } : null;
  } else state.picked = null;
  resetMaps();
}

function syncToggles() {
  $<HTMLInputElement>('t-prod').checked = state.toggles.prod;
  $<HTMLInputElement>('t-unit').checked = state.toggles.unit;
  $<HTMLInputElement>('t-test').checked = state.toggles.test;
  // Each view shows only its own checkboxes.
  $('t-prod').parentElement!.hidden = !state.toggles.testView;
  $('t-unit').parentElement!.hidden = !state.toggles.testView;
  $('t-test').parentElement!.hidden = state.toggles.testView;
  document.querySelectorAll<HTMLButtonElement>('#persp button').forEach(b =>
    b.classList.toggle('cur', (b.dataset.persp === 'tests') === state.toggles.testView));
  $<HTMLInputElement>('t-ctx').checked = state.toggles.ctx;
}

// ---------------------------------------------------------------- data, server status and live updates

async function load(keep: boolean) {
  const response = await fetch('/api/timeline', { cache: 'no-store' });
  // The first build of the server runs: show its steps, and load when it is done.
  if (response.status === 503) {
    startWaiting();
    return;
  }
  stopWaiting();
  document.querySelector('.loading-card')!.setAttribute('aria-busy', 'false');
  const next: Data = await response.json();
  next.flows ??= []; // a timeline from before the flows section
  if (state.proposal) {
    // A plan is open: the branch timeline waits for Map. The split view shows the code at once.
    branchData = next;
    renderControls();
    if (splitOn()) void update();
    void reloadPlan(state.proposal);
    return;
  }
  const first = !data;
  const h0 = hashParams();
  const wanted = first ? h0.get('proposal') ?? (h0.has('plan') ? next.proposal?.name ?? next.proposals?.[0]?.name : undefined) : undefined;
  // Follow the end: a view at the last step moves to the new last step when steps are added.
  const atEnd = !!data && state.pos === lastPos();
  data = next;
  if (first) runKeyScript();
  const prs = next.prs;
  const remote = prs.filter(p => p.kind === 'pr');
  const branch = next.sync?.branch ?? 'HEAD';
  $('stack-title').textContent = remote.length === 0 ? `${next.key.repo} · branch ${branch}`
    : remote.length === 1 ? `${next.key.repo} · PR #${remote[0].number}`
    : `${next.key.repo} · stack of ${remote.length} PRs: #${remote[0].number} … #${remote[remote.length - 1].number}`;
  document.title = pageTitle($('stack-title').textContent ?? '');
  renderSync(next.sync);
  buildTrack();
  if (first || !keep) applyHash();
  else {
    // Keep the PR, commit, mode, level and open boxes when they still exist.
    let pr = prByNumber(state.pr);
    if (atEnd && state.pr !== null && lastPos() > 0) { pr = prAt(next, lastPos()); state.pr = pr.number; state.pos = lastPos(); }
    if (state.pr !== null && !pr) { const top = prs[prs.length - 1]; state.pr = top.number; state.pos = top.lastPos; }
    else if (pr) state.pos = Math.min(Math.max(state.pos, pr.firstPos), pr.lastPos);
    if (state.mode === 'commit' && !next.selections['c:' + state.pos]) state.mode = 'upto';
    if (!next.proposal?.versions.some(v => v.number === state.listed)) state.listed = null;
  }
  await update();
  if (wanted && next.proposals?.some(x => x.name === wanted)) {
    await openProposal(wanted, { v: +(h0.get('v') ?? 0), commit: h0.get('mode') === 'commit' });
  }
  prefetchPlan();
}

interface Status {
  autoRefresh: boolean; stale: boolean; indexing: boolean; lastCheck: string; problem?: string; sync?: Sync; ui?: string;
  source?: string; building?: Building; failed?: string;
}

// ---------------------------------------------------------------- the first build

/** The timer of the next look at the first build; undefined when the page does not wait. */
let waiting: number | undefined;
/** Counts the waits: a look that started in an earlier one (its answer came after the data) does nothing. */
let waitRound = 0;

function startWaiting() {
  if (!document.body.classList.contains('waiting')) {
    // A new wait (also after a restart of the server): the card as new, not the end of the one before.
    document.body.classList.add('waiting');
    $('loading').hidden = false;
    $('loading-title').textContent = 'Building the map';
    document.querySelector('.loading-card')!.classList.remove('failed');
    $('loading-error').hidden = true;
    $('loading-steps').replaceChildren();
    document.querySelector('.loading-card')!.setAttribute('aria-busy', 'true');
    waitRound++;
  }
  if (waiting === undefined) void pollBuild(waitRound);
}

function stopWaiting() {
  window.clearTimeout(waiting);
  waiting = undefined;
  waitRound++;
  document.body.classList.remove('waiting');
  $('loading').hidden = true;
}

/** Looks at the first build twice a second, until the data is there, the build failed, or the server went. */
async function pollBuild(round: number) {
  waiting = -1; // a look runs
  let s: Status;
  try {
    s = await (await fetch('/api/status', { cache: 'no-store' })).json();
  } catch {
    if (round !== waitRound) return;
    return renderBuildEnd('The server stopped', 'Start it again to see the map.');
  }
  if (round !== waitRound) return;
  if (s.source) {
    $('loading-source').textContent = s.source;
    document.title = pageTitle(s.source);
  }
  if (s.failed) {
    // The steps up to the one that failed: the last look can be from before it.
    if (s.building) renderBuilding(s.building);
    return renderBuildEnd('The map could not be built', s.failed);
  }
  if (!s.building) {
    waiting = undefined;
    void load(false);
    return;
  }
  renderBuilding(s.building);
  waiting = window.setTimeout(() => void pollBuild(round), 500);
}

/** Draws the steps. A step that is there already keeps its element, so its spinner and dots run on. */
function renderBuilding(b: Building) {
  const view = buildView(b);
  const list = $('loading-steps');
  while (list.children.length > view.steps.length) list.lastElementChild!.remove();
  view.steps.forEach((step, i) => {
    let li = list.children[i] as HTMLLIElement | undefined;
    if (!li) {
      li = document.createElement('li');
      li.append(document.createElement('span'), document.createElement('span'));
      (li.lastElementChild as HTMLElement).className = 'count';
      li.lastElementChild!.setAttribute('aria-hidden', 'true');
      list.append(li);
    }
    li.className = step.state;
    const [text, count] = [li.firstElementChild as HTMLElement, li.lastElementChild as HTMLElement];
    text.className = step.state === 'active' ? 'dots' : '';
    if (text.textContent !== step.text) text.textContent = step.text;
    count.textContent = step.count ?? '';
  });
  // A screen reader hears a step when it starts, not each count.
  const now = view.steps[view.steps.length - 1].text;
  if ($('loading-announce').textContent !== now) $('loading-announce').textContent = now;
  const bar = $('loading-bar');
  bar.classList.toggle('indeterminate', view.fraction === undefined);
  (bar.firstElementChild as HTMLElement).style.width = view.fraction === undefined ? '' : `${Math.round(view.fraction * 100)}%`;
  $('loading-time').textContent = view.time;
}

/** The build ended with no data: the step that ran is marked, and the reason shown. The page does not look again. */
function renderBuildEnd(title: string, reason: string) {
  waiting = undefined;
  document.querySelector('.loading-card')!.setAttribute('aria-busy', 'false');
  $('loading-title').textContent = title;
  document.querySelector('.loading-card')!.classList.add('failed');
  document.querySelector('#loading-steps li.active')?.classList.replace('active', 'failed');
  const error = $('loading-error');
  error.textContent = reason;
  error.hidden = false;
}

/** The main script of this page (index-HASH.js); undefined in the Vite dev server. */
const ownBuild = document.querySelector<HTMLScriptElement>('script[src*="assets/index-"]')?.src.split('/').pop();

/** Reloads the page once when the server serves another UI build, for example after a restart with a new binary. */
function checkBuild(s: Status) {
  if (!s.ui || !ownBuild || s.ui === ownBuild) return;
  try {
    if (sessionStorage.getItem('reloadedFor') === s.ui) return; // reload once for each build, never in a loop
    sessionStorage.setItem('reloadedFor', s.ui);
  } catch { /* no storage: reload anyway */ }
  location.reload();
}

const SYNC_TEXT: Record<Sync['state'], (s: Sync) => string> = {
  'same': s => `${s.branch ?? 'HEAD'} = #${s.pr}`,
  'ahead': s => `${s.branch ?? 'HEAD'} · ↑${s.ahead} not pushed`,
  'behind': s => s.onPr !== undefined && s.onPr !== s.pr ? `on #${s.onPr}, below the top` : `${s.branch ?? 'HEAD'} · ↓${s.behind} behind #${s.pr}`,
  'diverged': s => `${s.branch ?? 'HEAD'} · ↑${s.ahead} ↓${s.behind} diverged`,
  'unrelated': s => `${s.branch ?? 'HEAD'} · not this stack`,
  'no-pr': s => `${s.branch ?? 'HEAD'} · no PR`,
  // A clone of the cache (`larch serve <link>`): as on GitHub, reloaded only on request.
  'remote': s => `${s.branch ?? (s.pr !== undefined ? '#' + s.pr : 'GitHub')} · from GitHub`,
};

/** The badge that compares the local checkout with GitHub, and the "Keep snapshot" button. */
function renderSync(s: Sync | undefined) {
  const badge = $('sync');
  badge.hidden = !s;
  if (!s) return;
  badge.textContent = (s.detached ? 'detached · ' : '') + SYNC_TEXT[s.state](s);
  badge.title = s.note + (s.tail ? '' : ' The timeline shows GitHub only.');
  // A link of either kind (a pull request, or a branch whose commits show) is the same: as on GitHub, not off.
  badge.dataset.state = s.state === 'remote' ? 'remote' : s.tail ? s.state : 'off';
  const live = data?.positions.some(p => p.kind === 'live') ?? false;
  const keep = $<HTMLButtonElement>('keep');
  keep.hidden = !s.tail || s.state === 'remote'; // a clone of the cache has no working tree to keep
  keep.disabled = !live;
  keep.title = live ? 'Keep the working tree now as a snapshot step' : 'No changes since the last step';
}

function renderStatus(s: Status) {
  checkBuild(s);
  $<HTMLInputElement>('auto').checked = s.autoRefresh;
  $('banner').hidden = !s.stale;
  const parts: string[] = [];
  if (s.indexing) parts.push('Indexing…');
  else if (s.lastCheck) parts.push('Checked ' + new Date(s.lastCheck).toLocaleTimeString());
  if (s.problem) parts.push('⚠ ' + s.problem);
  if (s.sync) renderSync(s.sync);
  const text = $('status-text');
  text.textContent = parts.join(' · ');
  text.title = '';
  $<HTMLInputElement>('auto').disabled = false;
  $<HTMLButtonElement>('refresh').disabled = s.indexing;
}

/**
 * The server stopped or cannot be reached: the page keeps the data it loaded last, so say so. The browser connects
 * again by itself, and the server sends a status event first, which renders the normal state again.
 */
function renderUnreachable() {
  const text = $('status-text');
  text.textContent = '⚠ Server not reachable';
  text.title = 'The map shows the data that the page loaded last. It loads the new data when the server is back.';
  $<HTMLInputElement>('auto').disabled = true;
  $<HTMLButtonElement>('refresh').disabled = true;
  $<HTMLButtonElement>('keep').disabled = true;
}

function connectEvents() {
  const events = new EventSource('/api/events');
  // After a reconnect (for example a restarted server) the data can be new: load it again.
  let opened = false;
  events.addEventListener('open', () => { if (opened) void load(true); opened = true; });
  events.addEventListener('error', renderUnreachable);
  events.addEventListener('status', e => renderStatus(JSON.parse((e as MessageEvent).data)));
  events.addEventListener('stale', e => renderStatus(JSON.parse((e as MessageEvent).data)));
  events.addEventListener('updated', () => { void load(true); });
}

async function refresh() {
  await fetch('/api/refresh', { method: 'POST' });
}

// ---------------------------------------------------------------- controls and keys

function setupControls() {
  for (const [id, key] of [['t-prod', 'prod'], ['t-test', 'test'], ['t-unit', 'unit'], ['t-ctx', 'ctx']] as const) {
    $<HTMLInputElement>(id).addEventListener('change', e => {
      state.toggles[key] = (e.target as HTMLInputElement).checked;
      void update();
    });
  }
  document.querySelectorAll<HTMLButtonElement>('#persp button').forEach(b => b.addEventListener('click', () => {
    const on = b.dataset.persp === 'tests';
    if (on === state.toggles.testView) return;
    state.toggles.testView = on;
    state.ov.pkg.clear(); state.ov.mod.clear();
    syncToggles();
    resetMaps();
    void update();
  }));
  $('b-fit').addEventListener('click', () => { map.fit(); map2.fit(); });
  $('b-open').addEventListener('click', () => {
    if (!graph) return;
    for (const p of graph.visPkgs) { state.ov.pkg.set(p.id, true); state.ov.mod.set('M:' + p.module, true); }
    void update();
  });
  $('b-close').addEventListener('click', () => {
    if (!graph) return;
    for (const p of graph.visPkgs) state.ov.pkg.set(p.id, false);
    void update();
  });
  document.querySelectorAll<HTMLButtonElement>('#mode button').forEach(b => b.addEventListener('click', () => {
    if (state.pr !== null) go(state.pr, state.pos, b.dataset.mode as Mode);
    else if (state.plan) goVersion(state.pos, b.dataset.mode as Mode);
  }));
  document.querySelectorAll<HTMLButtonElement>('#view button').forEach(b => b.addEventListener('click', () => {
    if (b.dataset.view === 'plan') { openPlan(); return; }
    if (pendingPlan) { pendingPlan = null; busy('plan', null); }
    if (state.proposal) backToBranch();
    else if (state.plan) select({ plan: false, pr: null, pos: lastPos() });
    setView(b.dataset.view as ViewName);
  }));
  $<HTMLSelectElement>('plan-pick').addEventListener('change', e => openPlan((e.target as HTMLSelectElement).value));
  $<HTMLSelectElement>('flow-pick').addEventListener('change', e => setView('flow', (e.target as HTMLSelectElement).value));
  $('flow-path').addEventListener('click', e => {
    const b = (e.target as HTMLElement).closest<HTMLElement>('button[data-path]');
    if (!b) return;
    state.path = b.dataset.path!;
    renderFlow();
    renderDetails();
  });
  document.querySelectorAll<HTMLButtonElement>('#lod button').forEach(b => b.addEventListener('click', () => {
    state.lod = b.dataset.lod as Lod;
    state.ov.pkg.clear(); state.ov.mod.clear();
    resetMaps();
    void update();
  }));
  $('timeline-info').addEventListener('click', () => setNotesOpen(!notesOpen));
  $('refresh').addEventListener('click', () => { void refresh(); });
  $('keep').addEventListener('click', () => { void fetch('/api/snapshot', { method: 'POST' }); });
  $('banner-refresh').addEventListener('click', () => { void refresh(); });
  $<HTMLInputElement>('auto').addEventListener('change', e => {
    void fetch('/api/autorefresh', { method: 'POST', body: String((e.target as HTMLInputElement).checked) });
  });
  window.addEventListener('hashchange', () => {
    if (!data) return;
    const h = hashParams();
    const same = h.has('plan') === state.plan
      && (h.get('pr') === String(state.pr) || (h.has('whole') && state.pr === null) || state.plan)
      && (h.get('c') ?? String(state.pos)) === String(state.pos) && (h.get('mode') ?? 'upto') === state.mode
      && (h.get('view') === 'flow' ? h.get('flow') : null) === (state.view === 'flow' ? state.flow : null);
    if (!same) { applyHash(); void update(); }
  });
  let resizeTimer: number | undefined;
  const refit = new ResizeObserver(() => {
    clearTimeout(resizeTimer);
    resizeTimer = window.setTimeout(() => { map.fit(false); if (codeGraph) map2.fit(false); }, 80);
  });
  refit.observe($('canvas'));
  refit.observe($('canvas2'));
  document.addEventListener('keydown', e => onKey(e.key, e));
}

function onKey(key: string, e?: KeyboardEvent) {
  if (!data || (e && ((e.target as HTMLElement).tagName === 'INPUT' || e.metaKey || e.ctrlKey || e.altKey))) return;
  const at = state.pr === null && !state.plan ? lastPos() + 1 : state.pos;
  if (key === 'ArrowRight') { if (state.pr !== null || state.plan) goPos(at + 1); e?.preventDefault(); }
  else if (key === 'ArrowLeft') { goPos(at - 1); e?.preventDefault(); }
  else if (key === 'Home') { goPos(1); e?.preventDefault(); }
  else if (key === 'End') { goPos(state.plan ? data.positions.length - 1 : lastPos()); e?.preventDefault(); }
  else if (key === 'w' || key === 'W') go(null);
  else if (key === 'f' || key === 'F') { map.fit(); if (codeGraph) map2.fit(); }
  else if (key === 'm' || key === 'M') setNotesOpen(!notesOpen);
  else if ((key === 'c' || key === 'C') && state.pr !== null) go(state.pr, state.pos, state.mode === 'commit' ? 'upto' : 'commit');
  else if ((key === 'c' || key === 'C') && state.plan && versionAt(state.pos) > 1) goVersion(state.pos, planMode() === 'commit' ? 'upto' : 'commit');
  else if (key === 'Escape') pick(null);
}

/**
 * Test hooks for headless screenshots: ?keys=Home,ArrowRight presses keys one after another; ?pick=OrderCache
 * selects that class after them.
 */
function runKeyScript() {
  const q = new URLSearchParams(location.search);
  const keys = (q.get('keys') ?? '').split(',').filter(Boolean);
  keys.forEach((k, i) => window.setTimeout(() => onKey(k), 600 * (i + 1)));
  const name = q.get('pick');
  if (name) window.setTimeout(() => {
    const c = graph && [...graph.classes.values()].find(x => x.t.name === name && x.role !== 'ghost');
    if (c) focusClass(c.id);
  }, 600 * (keys.length + 1));
}

/**
 * A stored timeline (`larch serve --timeline`) has no live API: /api/status is 404. Then the page asks for no live
 * updates and hides the controls for them. `nolive` in the hash also turns the updates off, for stable screenshots.
 */
async function startLive() {
  let stored = false;
  try {
    stored = (await fetch('/api/status', { cache: 'no-store' })).status === 404;
  } catch { /* not reachable now: the event source says so and tries again */ }
  document.body.classList.toggle('stored', stored);
  if (!stored && !hashParams().has('nolive')) connectEvents();
}

setupControls();
setupTrack();
void startLive();
void load(false);
