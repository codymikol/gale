/**
 * The gale credential in the web app (R-SEC-5, R-WEB-5, R-WEB-9): the words
 * the Settings → GitHub tab and the first-run screen show, what a form edit
 * amounts to, and the calls that make it. A token only ever travels from
 * here to gale, in a PUT body; gale never sends one back (G-3).
 */

import { ago } from './secrets.js';

/** Shown under a Token: polling and every Run share its one rate limit. */
export const RATE_LIMIT_WARNING =
  'With a Token, gale\'s polling and every Run share one GitHub rate limit of 5,000 requests an hour. ' +
  'Many Runs at once can trip GitHub\'s secondary limits; a GitHub App gives each owner its own rate limit.';

/** Where the Token comes from: its Command, or when its Value was set. */
export function sourceText(view, now = Date.now()) {
  if (!view?.kind) return 'None';
  return view.from === 'command' ? view.command : `Value, set ${ago(view.value_set_at, now)}`;
}

/** The credential's status in words. */
export function statusText(view) {
  switch (view?.status) {
    case 'ok': return 'Working';
    case 'failed': return `Failed: ${view.reason}`;
    case 'untested': return 'Not tested yet';
    default: return 'Not set';
  }
}

/** Whether gale has a GitHub credential that works (R-WEB-9). */
export function works(view) {
  return view?.status === 'ok';
}

/**
 * What the empty app shows first (R-WEB-9): `credential` until the gale
 * credential works, `checking` while its first test runs, then `add`.
 */
export function firstRunStep(view) {
  if (works(view)) return 'add';
  if (view?.status === 'untested') return 'checking';
  return 'credential';
}

/** The credential's kind in words. */
export function kindText(view) {
  if (view?.kind === 'app') return `GitHub App ${view.app_id}`;
  if (view?.kind === 'token') return 'Token';
  return 'None';
}

/**
 * What saving `draft` ({ kind, app_id, from, command, value }) would do to
 * `view`: the PUT body, or `null` when there is nothing to save. "Save
 * changes" stays disabled while it is null. An App needs its ID, and a key
 * (Command or Value) unless it already is an App, whose key it then keeps.
 */
export function changeFor(view, draft) {
  if (draft.kind === 'app') return appChangeFor(view, draft);
  if (draft.from === 'command') {
    const command = (draft.command ?? '').trim();
    if (!command) return null;
    if (view?.kind === 'token' && view.from === 'command' && view.command === command) return null;
    return { kind: 'token', command };
  }
  if (draft.from === 'value') {
    const value = (draft.value ?? '').trim();
    if (!value) return null;
    return { kind: 'token', value };
  }
  return null;
}

function appChangeFor(view, draft) {
  const text = String(draft.app_id ?? '').trim();
  if (!/^[1-9][0-9]*$/.test(text)) return null;
  const appId = Number(text);
  let key = null;
  if (draft.from === 'command') {
    const command = (draft.command ?? '').trim();
    if (command && !(view?.kind === 'app' && view.from === 'command' && view.command === command)) {
      key = { command };
    }
  } else if (draft.from === 'value') {
    const value = (draft.value ?? '').trim();
    if (value) key = { value };
  }
  if (view?.kind !== 'app') return key ? { kind: 'app', app_id: appId, ...key } : null;
  if (!key && view.app_id === appId) return null;
  return { kind: 'app', app_id: appId, ...(key ?? {}) };
}

const ownerOf = (repo) => String(repo ?? '').split('/')[0].toLowerCase();
const live = (consumers) => consumers.filter((c) => !c.removed);

/**
 * The App's installations as the GitHub tab lists them (R-WEB-5): owner,
 * the Consumers it covers, and requests left this hour. Empty for a Token.
 */
export function installationRows(view, consumers) {
  if (view?.kind !== 'app') return [];
  return (view.installations ?? []).map((i) => ({
    id: i.id,
    owner: i.owner,
    consumers: live(consumers).filter((c) => ownerOf(c.repo) === i.owner.toLowerCase())
      .map((c) => c.name).sort(),
    requestsLeft: i.requests_left,
    token: i.token,
    reason: i.reason,
  }));
}

/**
 * Owners with Consumers but no installation, with those Consumers: the App
 * makes them Unreachable (R-POL-1, R-WEB-5). Empty for a Token, or before
 * the installations are listed.
 */
export function uncoveredOwners(view, consumers) {
  if (view?.kind !== 'app' || !view.installations) return [];
  const covered = new Set(view.installations.map((i) => i.owner.toLowerCase()));
  const byOwner = new Map();
  for (const c of live(consumers)) {
    const owner = ownerOf(c.repo);
    if (covered.has(owner)) continue;
    if (!byOwner.has(owner)) byOwner.set(owner, []);
    byOwner.get(owner).push(c.name);
  }
  return [...byOwner].sort(([a], [b]) => a.localeCompare(b))
    .map(([owner, names]) => ({ owner, consumers: names.sort() }));
}

/**
 * The App's installation that serves `repo` (for its Forge credential,
 * R-SEC-6): `{ owner, bot }`, or null for a Token or an uncovered owner.
 */
export function appForge(view, repo) {
  if (view?.kind !== 'app') return null;
  const owner = ownerOf(repo);
  const inst = (view.installations ?? []).find((i) => i.owner.toLowerCase() === owner);
  return inst ? { owner: inst.owner, bot: view.bot } : null;
}

async function call(method, path, body) {
  const res = await fetch(`/api/forges/github/credential${path}`, {
    method,
    headers: body ? { 'content-type': 'application/json' } : {},
    body: body ? JSON.stringify(body) : undefined,
  });
  const json = await res.json();
  if (!res.ok) throw new Error(json?.error?.message ?? `gale answered ${res.status}.`);
  return json;
}

export const load = () => call('GET', '');
/** PUTs a body from `changeFor`. Resolves to the saved credential. */
export const save = (body) => call('PUT', '', body);
export const test = () => call('POST', '/test');
export const refresh = () => call('POST', '/refresh');
