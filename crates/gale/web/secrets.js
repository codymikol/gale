/**
 * Secrets in the web app (R-SEC-1, R-SEC-4, R-WEB-5): the words the
 * Settings → Secrets tab shows, what a form edit amounts to, and the calls
 * that make it. A Value only ever travels from here to gale, in a PUT body;
 * gale never sends one back.
 */

/** A Secret name is an environment variable name. */
export const NAME_PATTERN = /^[A-Z_][A-Z0-9_]*$/;

/** "just now", "5 minutes ago", "3 days ago". */
export function ago(iso, now = Date.now()) {
  const s = Math.max(0, (now - Date.parse(iso)) / 1000);
  const units = [['day', 86400], ['hour', 3600], ['minute', 60]];
  for (const [unit, size] of units) {
    const n = Math.floor(s / size);
    if (n >= 1) return `${n} ${unit}${n === 1 ? '' : 's'} ago`;
  }
  return 'just now';
}

/** Where an entry's value comes from: its Command, or when its Value was set. */
export function sourceText(entry, now = Date.now()) {
  return entry.kind === 'command' ? entry.command : `Value, set ${ago(entry.value_set_at, now)}`;
}

/** The entry's status in words. */
export function statusText(entry) {
  switch (entry.status) {
    case 'ok': return 'Working';
    case 'failed': return `Failed: ${entry.reason}`;
    default: return 'Not tested';
  }
}

/**
 * What saving `draft` ({ name, kind, command, value }) would do to `entry`
 * (null for a new one): `{ name, body }` for the PUT, or `null` when there
 * is nothing to save yet. "Save changes" stays disabled while it is null.
 */
export function changeFor(entry, draft) {
  const name = entry ? entry.name : (draft.name ?? '').trim();
  if (!NAME_PATTERN.test(name)) return null;
  if (draft.kind === 'command') {
    const command = (draft.command ?? '').trim();
    if (!command) return null;
    if (entry?.kind === 'command' && entry.command === command) return null;
    return { name, body: { command } };
  }
  if (draft.kind === 'value') {
    if (!draft.value) return null;
    return { name, body: { value: draft.value } };
  }
  return null;
}

async function call(method, path, body) {
  const res = await fetch(`/api/secrets${path}`, {
    method,
    headers: body ? { 'content-type': 'application/json' } : {},
    body: body ? JSON.stringify(body) : undefined,
  });
  if (res.status === 204) return null;
  const json = await res.json();
  if (!res.ok) throw new Error(json?.error?.message ?? `gale answered ${res.status}.`);
  return json;
}

const at = (name) => `/${encodeURIComponent(name)}`;

/** PUTs a change from `changeFor`. Resolves to the saved entry. */
export const save = ({ name, body }) => call('PUT', at(name), body);
export const remove = (name) => call('DELETE', at(name));
export const test = (name) => call('POST', `${at(name)}/test`);
export const refresh = (name) => call('POST', `${at(name)}/refresh`);
