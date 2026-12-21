// The view of a first build that runs (`building` in /api/status): the steps so far, the count of the step now, and
// the time since the start. No DOM here, so the unit tests run in Node.

export interface Building { steps: string[]; done: number; total: number; seconds: number }
export interface StepView { text: string; state: 'done' | 'active'; count?: string }
export interface BuildView { steps: StepView[]; fraction?: number; time: string }

/** The steps before the last are done; the last runs, with "1,240 of 3,100" when it counts. The bar has a fraction
 * only when the step counts: else it is indeterminate. */
export function buildView(b: Building): BuildView {
  const names = b.steps.length ? b.steps : ['Starting'];
  const counts = b.total > 0;
  const steps: StepView[] = names.map((text, i) => {
    const last = i === names.length - 1;
    const step: StepView = { text, state: last ? 'active' : 'done' };
    if (last && counts) step.count = `${b.done.toLocaleString('en-US')} of ${b.total.toLocaleString('en-US')}`;
    return step;
  });
  return { steps, fraction: counts ? Math.min(1, b.done / b.total) : undefined, time: clock(b.seconds) };
}

/** 0:42, 1:15, 1:02:05. */
export function clock(seconds: number): string {
  const s = Math.max(0, Math.floor(seconds));
  const two = (n: number) => String(n).padStart(2, '0');
  const h = Math.floor(s / 3600), m = Math.floor(s / 60) % 60;
  return h ? `${h}:${two(m)}:${two(s % 60)}` : `${m}:${two(s % 60)}`;
}
