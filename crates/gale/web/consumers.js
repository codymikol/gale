/**
 * Consumers in the web app (R-CON-1, R-CON-7, R-WEB-2, R-WEB-4): the Add
 * form's repo check, the GitHub repo and issue links, a header's first
 * condition, the Action timeline's words, two-step Remove, and the calls
 * behind them.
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

/** The GitHub page of `owner/name`, or `null` when it is not a repo. */
export function repoUrl(repo) {
  const slug = parseRepo(repo);
  return slug ? `https://github.com/${slug}` : null;
}

/** The GitHub page of issue `number` of `owner/name`, or `null`. */
export function issueUrl(repo, number) {
  const base = repoUrl(repo);
  return base && `${base}/issues/${number}`;
}

/** Conditions that need the Operator, shown in the attention colour. */
const ATTENTION = new Set(['add_failed', 'tip_failed', 'unreachable', 'secrets_unavailable', 'unhealthy']);

const GIB = 1024 ** 3;
const gib = (bytes) => String(Math.round((bytes / GIB) * 10) / 10);
const short = (sha) => String(sha ?? '').slice(0, 12);

/** Words for a Prepare's state. */
const PREPARE_STATE = {
  queued: 'queued for Prepare',
  evaluating: 'evaluating',
  building: 'building',
  retrying: 'waiting to retry Prepare',
  failed: 'failed Prepare',
};

/**
 * The Consumer panel's facts (R-WEB-4): the Prepared revision, the tip,
 * the spindrift release and the Footprint, as `{label, value}`.
 */
export function prepareFacts(consumer) {
  const prepared = consumer?.prepared;
  const tip = consumer?.clone?.tip;
  const facts = [{ label: 'Prepared revision', value: prepared ? short(prepared.sha) : 'none yet' }];
  if (tip) {
    const p = consumer.prepare;
    const state = p ? PREPARE_STATE[p.state] ?? p.state : prepared?.sha === tip ? 'Prepared' : null;
    facts.push({ label: 'Tip', value: state ? `${short(tip)}, ${state}` : short(tip) });
  }
  if (prepared) {
    const release = { label: 'spindrift', value: prepared.release };
    facts.push(release);
    const limit = `${gib(prepared.memory_limit_bytes)} GiB ${prepared.memory_limit_assumed ? 'assumed ' : ''}memory limit`;
    facts.push({
      label: 'Footprint',
      value: `${gib(prepared.footprint_bytes)} GiB: ${limit} plus the per-Run overhead`,
    });
  }
  return facts;
}

/** Retry prepare is offered only when the tip has failed Prepare (G-4). */
export function canRetryPrepare(consumer) {
  return consumer?.prepare?.state === 'failed';
}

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
/** Starts the failed tip's Prepare again. Resolves to the snapshot. */
export const retryPrepare = (name) => call('POST', `${at(name)}/retry-prepare`);
/** Pauses (`true`) or Resumes a Consumer (R-CON-6). Resolves to the snapshot. */
export const setPaused = (name, paused) => call('POST', `${at(name)}/${paused ? 'pause' : 'resume'}`);
/** Sets "Most Runs at once"; `null` for no limit. Resolves to the snapshot. */
export const setCap = (name, cap) => call('PATCH', at(name), { cap });

/**
 * "Most Runs at once" as typed: empty is no limit, else a whole number of
 * at least 1. Returns `{cap}` or `{error}`.
 */
export function parseCap(text) {
  const s = String(text ?? '').trim();
  if (s === '') return { cap: null };
  if (!/^\d+$/.test(s) || Number(s) < 1) {
    return { error: 'Most Runs at once is a whole number of at least 1, or empty for no limit.' };
  }
  return { cap: Number(s) };
}

/**
 * A header's live Runs against the cap (R-WEB-2), counting the Queue's
 * items with a live Run: "1 of 2 Runs", or "3 Runs" with no cap.
 */
export function runsLine(consumer, queue) {
  const live = (queue?.items ?? []).filter((i) => i.run).length;
  if (consumer?.cap != null) return `${live} of ${consumer.cap} Run${consumer.cap === 1 ? '' : 's'}`;
  return `${live} Run${live === 1 ? '' : 's'}`;
}

/** The Consumer's Actions, newest first. */
export const activity = async (name) =>
  (await call('GET', `/api/activity?consumer=${encodeURIComponent(name)}`)).actions;
