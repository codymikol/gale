/**
 * The gale credential in the web app (R-SEC-5, R-WEB-5, R-WEB-9): the words
 * the Settings → GitHub tab and the first-run screen show, what a form edit
 * amounts to, and the calls that make it. A token only ever travels from
 * here to gale, in a PUT body; gale never sends one back (G-3).
 */

import { ago } from './secrets.js';

/** Shown under a Token: polling and every Run share its one budget. */
export const RATE_LIMIT_WARNING =
  'With a Token, gale\'s polling and every Run share one GitHub rate limit of 5,000 requests an hour. ' +
  'Many Runs at once can trip GitHub\'s secondary limits; a GitHub App gives each owner its own budget.';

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

/**
 * What saving `draft` ({ from, command, value }) would do to `view`: the
 * PUT body, or `null` when there is nothing to save. "Save changes" stays
 * disabled while it is null.
 */
export function changeFor(view, draft) {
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

async function call(method, path, body) {
  const res = await fetch(`/api/credential${path}`, {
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
