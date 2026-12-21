/**
 * Runs in the web app (R-WEB-4, R-WEB-6, NF-2): which Run an issue panel
 * shows, its facts, the live log's lines and toggles, sticking to the
 * bottom, and the one log stream the app may have open.
 */

import { statusWord } from './queue.js';

const GIB = 1024 ** 3;
const gib = (bytes) => String(Math.round((bytes / GIB) * 10) / 10);

/**
 * The Run an issue panel shows: the one the route names (`&run=<id>`),
 * else the newest. `runs` are newest first.
 */
export function pickRun(runs, id) {
  return runs.find((r) => r.id === id) ?? runs[0] ?? null;
}

/** A Run's facts as `{label, value}`. */
export function runFacts(run) {
  const phase = run.live && run.phase ? ` (${run.phase})` : '';
  const facts = [
    { label: 'Status', value: `${statusWord(run.status)}${phase}` },
    { label: 'Kind', value: run.kind },
    { label: 'Revision', value: String(run.sha ?? '').slice(0, 12) },
    { label: 'Footprint', value: `${gib(run.footprint_bytes)} GiB` },
    { label: 'Started by', value: run.actor === 'operator' ? 'you' : 'gale' },
    { label: 'Started', value: run.created_at },
  ];
  if (run.ended_at) facts.push({ label: 'Ended', value: run.ended_at });
  if (run.reason) facts.push({ label: 'Reason', value: run.reason });
  if (run.pr_url) facts.push({ label: 'PR', value: run.pr_url });
  if (run.exit_code !== undefined && run.exit_code !== null) {
    facts.push({ label: 'Exit code', value: String(run.exit_code) });
  }
  facts.push({ label: 'Run', value: run.id });
  return facts;
}

/** The log's sources, in order: [id, label]. */
export const SOURCES = [
  ['output', 'Output'],
  ['report', 'Report'],
  ['pass', 'Agent'],
];

/** How many lines the log keeps. */
export const MAX_LINES = 5000;

/** The live log's lines and which sources are shown. */
export class LogLines {
  #lines = [];
  #hidden = new Set();

  constructor(limit = MAX_LINES) {
    this.limit = limit;
  }

  /** Adds one tagged line from the stream. */
  add(source, data) {
    this.#lines.push({
      source,
      text: String(data?.text ?? ''),
      label: source === 'pass' ? String(data?.pass ?? '') : '',
      stream: data?.stream ?? '',
    });
    if (this.#lines.length > this.limit) this.#lines.splice(0, this.#lines.length - this.limit);
  }

  clear() {
    this.#lines = [];
  }

  toggle(source) {
    if (this.#hidden.has(source)) this.#hidden.delete(source);
    else this.#hidden.add(source);
  }

  shown(source) {
    return !this.#hidden.has(source);
  }

  /** The lines of the shown sources, oldest first. */
  visible() {
    return this.#lines.filter((l) => !this.#hidden.has(l.source));
  }
}

/** Whether a scrolled element is at (or within a few px of) its bottom. */
export function atBottom({ scrollTop, clientHeight, scrollHeight }) {
  return scrollHeight - (scrollTop + clientHeight) <= 16;
}

export const logUrl = (id) => `/api/runs/${encodeURIComponent(id)}/log`;

/**
 * The app's log stream: at most one open at a time (R-WEB-6, NF-2), so
 * opening one closes any other. The browser resumes a dropped stream with
 * `Last-Event-ID` (the cursor) by itself.
 */
export class LogStreams {
  #EventSource;
  #current = null;

  constructor(EventSourceImpl = globalThis.EventSource) {
    this.#EventSource = EventSourceImpl;
  }

  /** How many log streams are open: 0 or 1. */
  get count() {
    return this.#current ? 1 : 0;
  }

  /**
   * Opens Run `id`'s log, calling `line(source, data)` for each line and
   * `end()` once the Run has ended and its log is read out. Returns the
   * function that closes it.
   */
  open(id, { line, end }) {
    this.#current?.close();
    const source = new this.#EventSource(logUrl(id));
    const mine = {
      close: () => {
        source.close();
        if (this.#current === mine) this.#current = null;
      },
    };
    for (const [tag] of SOURCES) {
      source.addEventListener(tag, (m) => {
        if (this.#current === mine) line(tag, JSON.parse(m.data));
      });
    }
    source.addEventListener('end', () => {
      if (this.#current !== mine) return;
      mine.close();
      end?.();
    });
    this.#current = mine;
    return mine.close;
  }
}

/** The app's one log stream. */
export const logStreams = new LogStreams();

async function call(path) {
  const res = await fetch(path);
  const json = await res.json();
  if (!res.ok) throw new Error(json?.error?.message ?? `gale answered ${res.status}.`);
  return json;
}

/** The issue's Runs, newest first. */
export const issueRuns = async (consumer, issue) =>
  (await call(`/api/runs?consumer=${encodeURIComponent(consumer)}&issue=${issue}&limit=50`)).runs;

/** The issue's Actions, newest first. */
export const issueActivity = async (consumer, issue) =>
  (await call(`/api/activity?issue=${encodeURIComponent(consumer)}/${issue}`)).actions;
