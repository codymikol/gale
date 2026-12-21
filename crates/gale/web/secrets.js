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

/** The `secrets` snapshot key of a scope: `gale`, or `consumer:<name>`. */
export const scopeKey = (consumer) => (consumer ? `consumer:${consumer}` : 'gale');

/**
 * The Consumer panel's Secrets rows (R-WEB-4): each name its Runs use, in
 * order, then any other entry of its own. `from` is `own` (Edit), `gale`
 * (inherited: Override) or `unset`; `entry` is the entry that applies.
 */
export function consumerRows(names, ownEntries, galeEntries) {
  const find = (list, name) => list.find((e) => e.name === name) ?? null;
  const row = (name) => {
    const mine = find(ownEntries, name);
    if (mine) return { name, from: 'own', entry: mine };
    const inherited = find(galeEntries, name);
    return { name, from: inherited ? 'gale' : 'unset', entry: inherited };
  };
  const extra = ownEntries
    .map((e) => e.name)
    .filter((n) => !names.includes(n))
    .sort();
  return [...names, ...extra].map(row);
}

/**
 * A Consumer's Forge credential (R-SEC-6): its own `GH_TOKEN` Secret, else
 * the GitHub App's installation for its owner (`app`, from
 * `credential.appForge`), else the gale-wide one, else none.
 */
export function forgeCredential(ownEntries, galeEntries, app = null) {
  const has = (list) => list.some((e) => e.name === 'GH_TOKEN');
  if (has(ownEntries)) return { from: 'own', text: 'Its own GH_TOKEN Secret.' };
  if (app) {
    const bot = app.bot ? `: its Runs push as ${app.bot}` : '';
    return { from: 'app', text: `The GitHub App’s installation for ${app.owner}${bot}.` };
  }
  if (has(galeEntries)) return { from: 'gale', text: 'The gale-wide GH_TOKEN Secret.' };
  return { from: 'none', text: 'None: gale fetches its Clone anonymously and its Runs get no GH_TOKEN.' };
}

/** The Consumers with entries of their own, by name (R-WEB-5). */
export function consumersWithOwn(snapshots) {
  return snapshots
    .filter((s) => s.scope?.startsWith('consumer:') && s.entries?.length)
    .map((s) => ({ consumer: s.scope.slice('consumer:'.length), names: s.entries.map((e) => e.name) }))
    .sort((a, b) => a.consumer.localeCompare(b.consumer));
}

async function call(method, path, body, consumer) {
  const base = consumer ? `/api/consumers/${encodeURIComponent(consumer)}/secrets` : '/api/secrets';
  const res = await fetch(`${base}${path}`, {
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

/**
 * PUTs a change from `changeFor`. Resolves to the saved entry. Each call
 * takes an optional Consumer name for that Consumer's own entries.
 */
export const save = ({ name, body }, consumer) => call('PUT', at(name), body, consumer);
export const remove = (name, consumer) => call('DELETE', at(name), undefined, consumer);
export const test = (name, consumer) => call('POST', `${at(name)}/test`, undefined, consumer);
export const refresh = (name, consumer) => call('POST', `${at(name)}/refresh`, undefined, consumer);
