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
  if (entry.not_used) return entry.not_used;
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

/** The GitHub Forge as the owner of Secrets; a string owner is a Consumer. */
export const GITHUB = Object.freeze({ forge: 'github' });

/** The `secrets` snapshot key of a scope: `gale`, `forge:<name>` or `consumer:<name>`. */
export const scopeKey = (owner) => {
  if (owner?.forge) return `forge:${owner.forge}`;
  return owner ? `consumer:${owner}` : 'gale';
};

const FORGE_TOKEN_NAMES = ['GH_TOKEN', 'FORGEJO_TOKEN'];

const find = (list, name) => list.find((e) => e.name === name) ?? null;

/**
 * The Consumer panel's Secrets rows (R-WEB-4): each name its Runs use, in
 * order, then any other entry of its own. `from` is `own` (Edit), `forge`
 * or `gale` (inherited: Override) or `unset`; `entry` is the entry that
 * applies.
 */
export function consumerRows(names, ownEntries, galeEntries, forgeEntries = []) {
  const row = (name) => {
    const mine = find(ownEntries, name);
    if (mine) return { name, from: 'own', entry: mine };
    const forge = find(forgeEntries, name);
    if (forge) return { name, from: 'forge', entry: forge };
    // gale never resolves a forge token from the gale-wide scope.
    const gale = FORGE_TOKEN_NAMES.includes(name) ? null : find(galeEntries, name);
    return { name, from: gale ? 'gale' : 'unset', entry: gale };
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
 * `credential.appForge`), else the GitHub Forge's `GH_TOKEN`, else none.
 */
export function forgeCredential(ownEntries, forgeEntries, app = null) {
  const has = (list) => list.some((e) => e.name === 'GH_TOKEN');
  if (has(ownEntries)) return { from: 'own', text: 'Its own GH_TOKEN Secret.' };
  if (app) {
    const bot = app.bot ? `: its Runs push as ${app.bot}` : '';
    return { from: 'app', text: `The GitHub App’s installation for ${app.owner}${bot}.` };
  }
  if (has(forgeEntries)) return { from: 'forge', text: 'The GitHub Forge’s GH_TOKEN Secret.' };
  return { from: 'none', text: 'None: gale fetches its Clone anonymously and its Runs get no GH_TOKEN.' };
}

/** The Consumers with entries of their own, by name (R-WEB-5). */
export function consumersWithOwn(snapshots) {
  return snapshots
    .filter((s) => s.scope?.startsWith('consumer:') && s.entries?.length)
    .map((s) => ({ consumer: s.scope.slice('consumer:'.length), names: s.entries.map((e) => e.name) }))
    .sort((a, b) => a.consumer.localeCompare(b.consumer));
}

function baseFor(owner) {
  if (owner?.forge) return `/api/forges/${owner.forge}/secrets`;
  return owner ? `/api/consumers/${encodeURIComponent(owner)}/secrets` : '/api/secrets';
}

async function call(method, path, body, owner) {
  const res = await fetch(`${baseFor(owner)}${path}`, {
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
 * takes an optional owner of the entry: a Consumer name or `GITHUB`.
 */
export const save = ({ name, body }, owner) => call('PUT', at(name), body, owner);
export const remove = (name, owner) => call('DELETE', at(name), undefined, owner);
export const test = (name, owner) => call('POST', `${at(name)}/test`, undefined, owner);
export const refresh = (name, owner) => call('POST', `${at(name)}/refresh`, undefined, owner);

/** The words for where an inherited row's entry lives; null for other rows. */
export const inheritedFrom = (from) => ({ gale: 'gale-wide', forge: 'GitHub Forge' }[from] ?? null);

/** The GitHub Forge's rows: it holds GH_TOKEN and nothing else. */
export function forgeRows(entries) {
  const entry = find(entries, 'GH_TOKEN');
  return [{ name: 'GH_TOKEN', from: entry ? 'own' : 'unset', entry }];
}

/** What a row's buttons do. gale only deletes an entry it does not use. */
export function rowActions({ from, entry }) {
  if (entry?.not_used) return ['delete'];
  if (from === 'own') return ['test', 'edit'];
  return [from === 'unset' ? 'set' : 'override'];
}
