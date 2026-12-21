/**
 * The Queue in the web app (R-WEB-1, R-WEB-3): which group each status is
 * in, the state filter's counts, the text filter, and a row's words. Pure,
 * apart from the shared `filters`.
 */

/** The state filter's choices, in order: [id, label]. */
export const GROUPS = [
  ['all', 'All'],
  ['attention', 'Needs attention'],
  ['live', 'Live'],
  ['queued', 'Queued'],
  ['waiting', 'Waiting'],
  ['done', 'Done'],
];

/** Each status's group (R-WEB-3). */
const GROUP_OF = {
  stranded: 'attention', 'startup-failed': 'attention', startup_failed: 'attention', failed: 'attention',
  ambiguous: 'attention', recoverable: 'attention', lost: 'attention',
  starting: 'live', running: 'live', gating: 'live', stopping: 'live', cancelling: 'live',
  eligible: 'queued', recover: 'queued',
  'touch-gated': 'waiting', touch_gated: 'waiting', blocked: 'waiting',
  complete: 'done', declined: 'done', cancelled: 'done',
};

export const groupOf = (status) => GROUP_OF[status] ?? 'queued';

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
      if (!matches(item, c, text)) continue;
      out.all++;
      out[groupOf(item.status)]++;
    }
  }
  return out;
}

/** The consumer's rows both filters keep, by number. */
export function visible(consumer, queue, group, text) {
  return (queue?.items ?? [])
    .filter((i) => (group === 'all' || groupOf(i.status) === group) && matches(i, consumer, text))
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
