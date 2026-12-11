// Words for changes, states and counts, shared by the map and the side panel.
import type { ClassKey, ClassNode } from './graph';

export const CHANGE_LABEL: Record<string, string> = {
  ADDED: 'added', REMOVED: 'removed', MOVED: 'moved', SIG: 'signature changed', BODY: 'body changed',
};
export const STATE_LABEL: Record<string, string> = {
  NEWLY_USED: 'newly used', NO_LONGER_USED: 'no longer used', USE_MOVED: 'use moved',
  REFACTOR_MOVE: 'use moved by refactoring',
};
export const BAR_KEYS: ClassKey[] = ['ADDED', 'MOVED', 'SIG', 'BODY', 'REMOVED', 'ghost', 'NEWLY_USED', 'USE_MOVED',
  'NO_LONGER_USED', 'REFACTOR_MOVE', 'context'];

export function summaryText(counts: Partial<Record<ClassKey, number>>): string {
  const n = (k: ClassKey) => counts[k] ?? 0;
  const parts: string[] = [];
  if (n('ADDED')) parts.push(`${n('ADDED')} added`);
  if (n('MOVED')) parts.push(`${n('MOVED')} moved in`);
  if (n('ghost')) parts.push(`${n('ghost')} moved out`);
  if (n('SIG') + n('BODY')) parts.push(`${n('SIG') + n('BODY')} modified`);
  if (n('REMOVED')) parts.push(`${n('REMOVED')} removed`);
  if (n('NEWLY_USED')) parts.push(`${n('NEWLY_USED')} newly used`);
  if (n('NO_LONGER_USED')) parts.push(`${n('NO_LONGER_USED')} no longer used`);
  if (n('USE_MOVED')) parts.push(`${n('USE_MOVED')} use moved`);
  if (n('REFACTOR_MOVE')) parts.push(`${n('REFACTOR_MOVE')} refactoring move${n('REFACTOR_MOVE') === 1 ? '' : 's'}`);
  if (n('context')) parts.push(`${n('context')} context`);
  return parts.join(' · ') || 'no changes';
}

export function describeClass(c: ClassNode): string {
  if (c.role === 'touched') return CHANGE_LABEL[c.change!] + (c.movedFrom ? ` (from ${c.movedFrom.fqn})` : '');
  if (c.role === 'related') return STATE_LABEL[c.state!];
  if (c.role === 'ghost') return `moved away to ${c.movedTo!.fqn}`;
  return 'context (unchanged, ranked near the change)';
}
export function describeShort(c: ClassNode): string {
  if (c.role === 'touched') return c.change === 'MOVED' ? 'moved in' : CHANGE_LABEL[c.change!];
  if (c.role === 'related') return STATE_LABEL[c.state!];
  if (c.role === 'ghost') return 'moved out';
  return 'context';
}
