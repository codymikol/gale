/**
 * Consumers in the web app (R-CON-1, R-CON-7, R-WEB-2, R-WEB-4): the Add
 * form's repo check, a header's first condition, the Action timeline's
 * words, two-step Remove, and the calls behind them.
 */

const OWNER = /^[A-Za-z0-9][A-Za-z0-9-]{0,38}$/;
const NAME = /^[A-Za-z0-9._-]{1,100}$/;

/**
 * `owner/name` from what the Operator typed (a trailing `.git` or a
 * `https://github.com/` prefix is fine), or `null` when it is not a repo.
 */
export function parseRepo(text) {
  let s = String(text ?? '').trim().replace(/^https:\/\/github\.com\//, '').replace(/\/$/, '');
  s = s.replace(/\.git$/, '');
  const parts = s.split('/');
  if (parts.length !== 2) return null;
  const [owner, name] = parts;
  if (!OWNER.test(owner) || !NAME.test(name) || name === '.' || name === '..') return null;
  return `${owner}/${name}`;
}

/** Conditions that need the Operator, shown in the attention colour. */
const ATTENTION = new Set(['add_failed']);

/** The condition a Consumer header shows: its first, or `null`. */
export function firstCondition(consumer) {
  const c = consumer?.conditions?.[0];
  return c ? { code: c.code, sentence: c.sentence, attention: ATTENTION.has(c.code) } : null;
}

/** One Action as a timeline line, naming its Actor. */
export function actionLine(action) {
  return `${action.actor === 'operator' ? 'You' : 'gale'}: ${action.detail}`;
}

/**
 * Two-step Remove: `idle` -click-> `confirm` -click-> `removing`;
 * `cancel` goes back, and a failed removal asks again.
 */
export function removeStep(step, event) {
  switch (`${step}:${event}`) {
    case 'idle:click': return 'confirm';
    case 'confirm:click': return 'removing';
    case 'confirm:cancel': return 'idle';
    case 'removing:failed': return 'confirm';
    default: return step;
  }
}

async function call(method, path, body) {
  const res = await fetch(path, {
    method,
    headers: body ? { 'content-type': 'application/json' } : {},
    body: body ? JSON.stringify(body) : undefined,
  });
  if (res.status === 204) return null;
  const json = await res.json();
  if (!res.ok) throw new Error(json?.error?.message ?? `gale answered ${res.status}.`);
  return json;
}

const at = (name) => `/api/consumers/${encodeURIComponent(name)}`;

/** Adds `repo` (`owner/name`). Resolves to the new Consumer's snapshot. */
export const add = (repo) => call('POST', '/api/consumers', { repo });
export const remove = (name) => call('DELETE', at(name));
/** The Consumer's Actions, newest first. */
export const activity = async (name) =>
  (await call('GET', `/api/activity?consumer=${encodeURIComponent(name)}`)).actions;
