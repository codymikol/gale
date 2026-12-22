/**
 * The Queue in the web app (R-WEB-1, R-WEB-3): which group each status is
 * in, the state filter's counts, the text filter, and a row's words. Pure,
 * apart from the shared `filters`. Items for issues closed on the forge
 * (`closed`) are in no count and no list.
 */

/** The state filter's choices, in order: [id, label]. */
export const GROUPS = [
  ['all', 'All'],
  ['attention', 'Needs attention'],
  ['running', 'Running'],
  ['queued', 'Queued'],
  ['blocked', 'Blocked'],
];

/**
 * Each status's group (R-WEB-3). Ended statuses are in no narrower group, so
 * only All shows them; an unlisted status falls back to queued.
 */
const GROUP_OF = {
  stranded: 'attention', 'startup-failed': 'attention', startup_failed: 'attention', failed: 'attention',
  ambiguous: 'attention', recoverable: 'attention', lost: 'attention',
  starting: 'running', running: 'running', gating: 'running', stopping: 'running', cancelling: 'running',
  eligible: 'queued', recover: 'queued',
  'touch-gated': 'blocked', touch_gated: 'blocked', blocked: 'blocked',
  complete: null, declined: null, cancelled: null,
};

export const groupOf = (status) => (Object.hasOwn(GROUP_OF, status) ? GROUP_OF[status] : 'queued');

/** The status's mark class: its group, or `done` for an ended Run. */
export const markOf = (status) => groupOf(status) ?? 'done';

/** The status as a word. */
const STATUS_WORDS = {
  eligible: 'Queued',
  recover: 'Recover',
  blocked: 'Blocked',
  touch_gated: 'Touch-gated',
  'touch-gated': 'Touch-gated',
  stranded: 'Stranded',
  startup_failed: 'Startup failed',
  'startup-failed': 'Startup failed',
};

export const statusWord = (status) =>
  STATUS_WORDS[status] ?? String(status ?? '').replace(/^./, (c) => c.toUpperCase());

/** A row's second line: the status and its reason. */
export const rowLine = (item) => `${statusWord(item.status)} · ${item.reason}`;

/** How long ago `iso` was, in one short unit: `now`, `5m`, `3h`, `2d`. */
export function age(iso, now = Date.now()) {
  const secs = Math.max(0, (now - Date.parse(iso)) / 1000);
  if (!Number.isFinite(secs) || secs < 60) return 'now';
  if (secs < 3600) return `${Math.floor(secs / 60)}m`;
  if (secs < 86400) return `${Math.floor(secs / 3600)}h`;
  return `${Math.floor(secs / 86400)}d`;
}

/** Whether the text filter keeps `item` of `consumer`. */
export function matches(item, consumer, text) {
  const t = String(text ?? '').trim().toLowerCase().replace(/^#/, '');
  if (!t) return true;
  return [String(item.number), item.title, consumer?.name, consumer?.repo]
    .some((s) => String(s ?? '').toLowerCase().includes(t));
}

/** Per group, how many items the text filter keeps, across `consumers`. */
export function counts(consumers, queues, text) {
  const out = Object.fromEntries(GROUPS.map(([id]) => [id, 0]));
  for (const c of consumers) {
    for (const item of queues.get(c.name)?.items ?? []) {
      if (item.closed === true || !matches(item, c, text)) continue;
      out.all++;
      const group = groupOf(item.status);
      if (group) out[group]++;
    }
  }
  return out;
}

/** The consumer's rows both filters keep, by number. */
export function visible(consumer, queue, group, text) {
  return (queue?.items ?? [])
    .filter((i) => i.closed !== true && (group === 'all' || groupOf(i.status) === group) && matches(i, consumer, text))
    .sort((a, b) => a.number - b.number);
}

/** The state and text filters' choice, shared by the header and the list. */
export class Filters extends EventTarget {
  group = 'all';
  text = '';

  set({ group = this.group, text = this.text }) {
    if (group === this.group && text === this.text) return;
    this.group = group;
    this.text = text;
    this.dispatchEvent(new Event('change'));
  }
}

/** The app's one filter state. */
export const filters = new Filters();
