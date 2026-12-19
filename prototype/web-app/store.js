// PROTOTYPE: throwaway. An in-memory, simulated gale. Nothing persists; reload to reset.
// Stands in for the real `store.js` EventTarget fed by `/api/events` (ADR 0007).
// Emits 'change' on every state change, and 'log' ({id, line}) for per-Run log lines.

export const store = new EventTarget();

const LIVE = ['starting', 'running', 'gating'];
export const isLive = (r) => LIVE.includes(r.state);
const KIND_RANK = { recover: 0, research: 1, dispatch: 2 };
const UNEXPECTED = ['relay-failed', 'landing-failed', 'mergeable-unknown'];
const EXPLICIT = ['ci-red', 'fix-exhausted', 'merge-guard-hit', 'budget-exhausted'];

let tick = 0;
let nextRun = 140;
const now = () => Date.now();
const sha = () => Math.random().toString(16).slice(2, 9);

const S = {
  host: { name: 'local', runtime: 'podman', memoryGiB: 31.5, reserveGiB: 0.5, operatorFigure: null },
  streams: { state: 1, logs: new Set() }, // open SSE connections, to watch the 6-per-origin limit
  consumers: [
    c('api', 'acme/api', '.', 6, 3),
    c('web', 'acme/web', 'nix/spindrift', 4, 2),
    c('infra', 'acme/infra', '.', 6, 1, { unhealthy: true }),
    c('ml', 'acme/ml-pipeline', '.', 9, 1, { secretsUnavailable: 'ANTHROPIC_API_KEY: command `op read …` exited 1' }),
    c('dotfiles', 'cmikol/dotfiles', '.', 3, 1, { paused: true }),
    c('widgets', 'oss/widgets', '.', 4, 2, { unreachable: true }),
  ],
  queue: [],
  runs: [],
  activity: [],
  logs: new Map(),
};
store.state = S;

function c(name, repo, flakePath, footprint, cap, extra = {}) {
  const rev = sha();
  return {
    name, repo, flakePath, footprint, cap, lastLaunch: 0,
    paused: false, unhealthy: false, secretsUnavailable: null, unreachable: false,
    prepared: { rev, at: now() - 3600e3 }, tip: rev, prepare: 'idle', prepareTicks: 0, fallback: false,
    ...extra,
  };
}

const titles = [
  'Add rate limiting to /v1/upload', 'Flaky test in billing reconcile', 'Migrate config loader to serde',
  'Research: is sqlite WAL safe on NFS?', 'Dark mode for settings page', 'Paginate audit log endpoint',
  'Retry webhooks with jitter', 'Drop Node 18 from CI matrix', 'Typo in onboarding email',
  'Investigate p99 regression on search', 'Split monolith router', 'Add CSV export to reports',
];
let issueN = 400;
function q(consumer, kind, status = 'eligible', extra = {}) {
  S.queue.push({
    consumer, n: ++issueN, title: titles[issueN % titles.length], kind, status,
    reason: '', tier: (issueN % 3) + 1, age: tick - issueN, runNext: false, ...extra,
  });
}
// Seed the Queues.
q('api', 'dispatch'); q('api', 'dispatch'); q('api', 'research'); q('api', 'dispatch', 'blocked', { reason: 'blocked by #388 (open)' });
q('web', 'dispatch'); q('web', 'dispatch'); q('web', 'dispatch', 'blocked', { reason: 'blocked by #401, #402 (open)' });
q('web', 'dispatch', 'stranded', { reason: 'agent-in-progress, but no gale Run and the claim lock is free' });
q('infra', 'dispatch'); q('ml', 'research'); q('dotfiles', 'dispatch'); q('widgets', 'dispatch');
q('api', 'dispatch', 'recover', { kind: 'recover', reason: 'agent-failed: relay-failed (unexpected)' });

function log(id, src, text) {
  const line = { src, text, t: now() };
  if (!S.logs.has(id)) S.logs.set(id, []);
  S.logs.get(id).push(line);
  store.dispatchEvent(new CustomEvent('log', { detail: { id, line } }));
}
function activity(actor, text) {
  S.activity.unshift({ t: now(), actor, text });
  S.activity.length = Math.min(S.activity.length, 40);
}

export const consumer = (name) => S.consumers.find((x) => x.name === name);
export const run = (id) => S.runs.find((r) => r.id === Number(id));

export function conditions(c) {
  const out = [];
  if (c.unreachable) out.push({ key: 'unreachable', label: 'Unreachable', tone: 'bad', why: 'the gale credential cannot see this repo' });
  if (c.secretsUnavailable) out.push({ key: 'secrets', label: 'Secrets unavailable', tone: 'bad', why: c.secretsUnavailable });
  if (c.unhealthy) out.push({ key: 'unhealthy', label: 'Unhealthy', tone: 'bad', why: '2 consecutive Startup failures' });
  if (c.paused) out.push({ key: 'paused', label: 'Paused', tone: 'warn', why: 'paused by the Operator' });
  if (c.prepare === 'preparing') out.push({ key: 'preparing', label: 'Preparing', tone: 'info', why: `preparing ${c.tip}` });
  if (c.fallback) out.push({ key: 'fallback', label: 'Tip broken', tone: 'warn', why: `${c.tip} failed Prepare; Runs use ${c.prepared.rev}` });
  if (!c.prepared) out.push({ key: 'unprepared', label: 'No Prepared revision', tone: 'warn', why: 'nothing launches until Prepare succeeds' });
  return out;
}
const blocksLaunch = (c) => c.paused || c.unhealthy || c.secretsUnavailable || c.unreachable || !c.prepared;

export function capacity() {
  const total = (S.host.operatorFigure ?? S.host.memoryGiB - S.host.reserveGiB);
  const runs = S.runs.filter(isLive).map((r) => ({ id: r.id, label: `${r.consumer}#${r.n}`, consumer: r.consumer, gib: r.footprint }));
  const prepares = S.consumers.filter((x) => x.prepare === 'preparing').length ? 2 : 0;
  const used = runs.reduce((a, r) => a + r.gib, 0) + prepares;
  return { total, used, free: total - used, runs, prepares };
}

// ---- admission: the greedy walk (ADR 0003 as amended) ----
function admit() {
  // Touch-gated issues free up when the Run they overlap ends.
  for (const it of S.queue) {
    if (it.status === 'touch-gated' && !S.runs.some((r) => isLive(r) && r.consumer === it.consumer && r.n === it.gatedBy)) {
      it.status = 'eligible'; it.reason = '';
    }
  }
  const cands = S.queue.filter((i) => i.status === 'eligible' || i.status === 'recover');
  cands.sort((a, b) =>
    (b.runNext - a.runNext) || (KIND_RANK[a.kind] - KIND_RANK[b.kind]) || (a.tier - b.tier) ||
    (consumer(a.consumer).lastLaunch - consumer(b.consumer).lastLaunch) || (a.age - b.age));
  let held = false;
  cands.forEach((it, i) => {
    it.order = i + 1;
    const con = consumer(it.consumer);
    const cap = capacity();
    const liveHere = S.runs.filter((r) => isLive(r) && r.consumer === it.consumer).length;
    if (blocksLaunch(con)) return (it.verdict = `Consumer ${conditions(con)[0]?.label ?? 'blocked'}`);
    if (held) return (it.verdict = 'behind a starved front candidate');
    if (!it.runNext && liveHere >= con.cap) return (it.verdict = `Consumer cap ${liveHere}/${con.cap}`);
    if (con.footprint > cap.free) {
      if (i === 0 || it.runNext) held = true; // hold Capacity for the front candidate
      return (it.verdict = `waits for Capacity: needs ${con.footprint} GiB, ${cap.free.toFixed(1)} free`);
    }
    // Rough touch gate: one in three dispatch picks overlaps a live Run of its Consumer.
    const overlap = it.kind === 'dispatch' && liveHere > 0 && (it.n % 3 === 0)
      && S.runs.find((r) => isLive(r) && r.consumer === it.consumer);
    if (overlap) {
      it.status = 'touch-gated'; it.gatedBy = overlap.n;
      it.reason = `touches src/${it.consumer}/** overlap #${overlap.n} (${overlap.state})`;
      return (it.verdict = 'Touch-gated');
    }
    launch(it);
  });
}

function launch(it, actor = 'gale') {
  S.queue = S.queue.filter((x) => x !== it);
  const con = consumer(it.consumer);
  con.lastLaunch = tick;
  const r = {
    id: ++nextRun, consumer: it.consumer, n: it.n, title: it.title, kind: it.kind, state: 'starting',
    phase: null, overlay: null, outcome: null, reason: null, hasBundle: false, rev: con.prepared.rev,
    footprint: con.footprint, started: now(), ended: null, ticks: 0, stuck: Math.random() < 0.35,
    cancelSince: null, declines: 0,
  };
  S.runs.unshift(r);
  activity(actor, `launched ${r.kind} Run ${r.id} for ${r.consumer}#${r.n}${it.runNext ? ' (Run next)' : ''}`);
  log(r.id, 'output', `$ nix run git+file://~/.gale/repos/${con.name}?rev=${r.rev}&dir=${con.flakePath}# -- ${r.kind} ${r.n} --no-build`);
}

function end(r, state, extra = {}) {
  Object.assign(r, { state, overlay: null, ended: now() }, extra);
  log(r.id, 'report', JSON.stringify({ op: state === 'settled' ? 'settled' : state, outcome: r.outcome, reason: r.reason }));
  activity('gale', `Run ${r.id} (${r.consumer}#${r.n}) ${state}${r.outcome ? ': ' + r.outcome : ''}${r.reason ? ' (' + r.reason + ')' : ''}`);
  if (['declined', 'cancelled'].includes(state)) q(r.consumer, r.kind === 'recover' ? 'dispatch' : r.kind, 'eligible', { n: r.n, title: r.title });
  if (r.outcome === 'failed' && UNEXPECTED.includes(r.reason)) {
    q(r.consumer, 'recover', 'recover', { n: r.n, title: r.title, reason: `agent-failed: ${r.reason} (unexpected)` });
    activity('gale', `queued automatic recover for ${r.consumer}#${r.n}`);
  }
}

const chatter = {
  output: ['building context…', 'reading src/lib.rs', 'running cargo test', 'test result: ok. 142 passed', 'editing 3 files', 'git commit -m "…"'],
  pass: ['[pass] model: planning edit', '[pass] tool_use: Edit src/router.rs', '[pass] tool_result: ok', '[pass] thinking…'],
};
function step() {
  tick++;
  for (const r of S.runs.filter(isLive)) {
    r.ticks++;
    const src = r.state === 'running' ? (Math.random() < 0.6 ? 'pass' : 'output') : 'output';
    log(r.id, src, chatter[src][Math.floor(Math.random() * chatter[src].length)]);
    if (r.overlay === 'cancelling') {
      if (!r.stuck && now() - r.cancelSince > 3000) end(r, 'cancelled');
      continue;
    }
    if (r.overlay === 'stopping' && r.ticks > 3) { r.state = 'gating'; r.phase = null; }
    if (r.state === 'starting' && r.ticks > 2) {
      if (Math.random() < 0.07) { end(r, 'declined', { reason: 'claimed by someone else' }); continue; }
      r.state = r.kind === 'recover' ? 'gating' : 'running'; r.phase = r.kind === 'recover' ? null : 'initial'; r.ticks = 0;
      log(r.id, 'report', JSON.stringify({ op: 'claimed', issue: r.n }));
    } else if (r.state === 'running') {
      if (r.ticks === 6 && Math.random() < 0.5) { r.phase = 'fix-pass-1'; log(r.id, 'report', '{"op":"phase","phase":"fix-pass-1"}'); }
      if (r.ticks > 9) { r.state = 'gating'; r.phase = null; r.ticks = 0; log(r.id, 'report', '{"op":"gating"}'); }
    } else if (r.state === 'gating' && r.ticks > 4) {
      const x = Math.random();
      if (x < 0.55) end(r, 'settled', { outcome: 'complete' });
      else if (x < 0.7) end(r, 'settled', { outcome: 'failed', reason: EXPLICIT[Math.floor(Math.random() * 4)] });
      else if (x < 0.82) end(r, 'settled', { outcome: 'failed', reason: UNEXPECTED[Math.floor(Math.random() * 3)], hasBundle: true });
      else if (x < 0.92) end(r, 'settled', { outcome: 'recoverable' });
      else end(r, 'settled', { outcome: 'ambiguous' });
    }
  }
  for (const con of S.consumers) {
    if (con.prepare === 'preparing' && ++con.prepareTicks > 5) {
      con.prepare = 'idle';
      if (Math.random() < 0.25) { con.fallback = true; activity('gale', `Prepare of ${con.name}@${con.tip} failed; falling back to ${con.prepared?.rev}`); }
      else { con.prepared = { rev: con.tip, at: now() }; con.fallback = false; activity('gale', `Prepared ${con.name}@${con.tip}`); }
    }
  }
  if (tick % 12 === 0) { // the world moves: new issues, a pushed tip
    const pick = S.consumers[tick % S.consumers.length];
    q(pick.name, tick % 4 === 0 ? 'research' : 'dispatch');
    if (tick % 36 === 0 && pick.prepare === 'idle') { pick.tip = sha(); pick.prepare = 'preparing'; pick.prepareTicks = 0; }
  }
  S.runs = S.runs.filter((r, i) => isLive(r) || i < 40);
  admit();
  emit();
}
const emit = () => store.dispatchEvent(new Event('change'));

// ---- Operator controls (POST actions in the real thing) ----
export const act = {
  runNext({ consumer: cn, n }) { const it = S.queue.find((i) => i.consumer === cn && i.n === Number(n)); it.runNext = true; activity('Operator', `Run next: ${cn}#${n}`); },
  stop({ id }) { const r = run(id); r.overlay = 'stopping'; r.ticks = 0; activity('Operator', `Stop Run ${id}`); log(id, 'output', 'gale: SIGTERM (drain and settle)'); },
  cancel({ id }) { const r = run(id); r.overlay = 'cancelling'; r.cancelSince = now(); activity('Operator', `Cancel Run ${id}`); log(id, 'output', 'gale: SIGTERM, SIGTERM (abort)'); },
  kill({ id }) { const r = run(id); activity('Operator', `Force kill Run ${id}`); log(id, 'output', 'gale: SIGKILL; removed container agent-…-issue-' + r.n); end(r, 'cancelled'); },
  retry({ id }) { const r = run(id); r.retried = true; q(r.consumer, r.kind === 'recover' ? 'dispatch' : r.kind, 'eligible', { n: r.n, title: r.title }); activity('Operator', `Retry ${r.consumer}#${r.n}: re-labelled to its Queue`); },
  recover({ id }) { const r = run(id); r.retried = true; const it = { consumer: r.consumer, n: r.n, title: r.title, kind: 'recover', runNext: true }; S.queue.push(it); launch(it, 'Operator'); },
  pause({ consumer: cn }) { consumer(cn).paused = true; activity('Operator', `Pause ${cn}`); },
  resume({ consumer: cn }) { const x = consumer(cn); x.paused = false; x.unhealthy = false; activity('Operator', `Resume ${cn}${' (clears Unhealthy)'}`); },
  addConsumer({ repo, flakePath, cap }) {
    const name = repo.split('/').pop();
    const x = c(name, repo, flakePath || '.', 5, Number(cap) || 1);
    x.prepared = null; x.prepare = 'preparing'; x.prepareTicks = 0;
    S.consumers.push(x);
    activity('Operator', `added Consumer ${repo}; cloning into ~/.gale/repos/${name} and Preparing`);
    return name;
  },
};
export function dispatch(name, data) { act[name](data); admit(); emit(); }

export function openLog(id) { S.streams.logs.add(Number(id)); emit(); }
export function closeLog(id) { S.streams.logs.delete(Number(id)); emit(); }

export const fmtAgo = (t) => { const s = Math.round((now() - t) / 1000); return s < 60 ? `${s}s` : s < 3600 ? `${Math.floor(s / 60)}m` : `${Math.floor(s / 3600)}h`; };
export function controlsFor(r) {
  if (isLive(r)) {
    if (r.overlay === 'cancelling') return now() - r.cancelSince > 5000 ? ['kill'] : [];
    if (r.overlay === 'stopping') return ['cancel'];
    return ['stop', 'cancel'];
  }
  if (r.retried) return [];
  const out = [];
  if ((r.outcome === 'failed' || r.outcome === 'ambiguous' || r.state === 'startup-failed')) out.push('retry');
  if (r.outcome === 'failed' && r.hasBundle) out.push('recover');
  return out;
}
export const stateLabel = (r) => r.overlay ?? (r.state === 'settled' ? `settled: ${r.outcome}` : r.state);

// Seed a few Runs so the screen isn't empty, then start the clock.
admit();
for (let i = 0; i < 8; i++) step();
const old = { id: ++nextRun, consumer: 'infra', n: 377, title: 'Bump terraform providers', kind: 'dispatch', state: 'startup-failed', reason: 'flake broken: attribute `spindrift` missing', outcome: null, ended: now() - 900e3, started: now() - 960e3, footprint: 6, rev: sha() };
S.runs.push(old);
setInterval(step, 1200);
