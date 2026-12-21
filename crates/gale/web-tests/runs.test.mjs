// The issue panel and live log (R-WEB-4, R-WEB-6, NF-2): which Run the
// panel shows, its facts, the log's lines and toggles, sticking to the
// bottom, and at most one log stream at a time.
// Run by `cargo test --test web_js`.
import { test } from 'node:test';
import assert from 'node:assert/strict';

class FakeEventSource extends EventTarget {
  static all = [];
  constructor(url) {
    super();
    this.url = url;
    this.closed = false;
    FakeEventSource.all.push(this);
  }
  emit(type, data, id = '') {
    this.dispatchEvent(Object.assign(new Event(type), { data: JSON.stringify(data), lastEventId: id }));
  }
  close() {
    this.closed = true;
  }
}

const { pickRun, runFacts, LogLines, SOURCES, atBottom, LogStreams, logUrl } = await import(
  '../web/runs.js'
);

const run = (id, extra = {}) => ({
  id,
  consumer: 'api',
  issue: 7,
  kind: 'dispatch',
  state: 'running',
  status: 'running',
  live: true,
  phase: 'initial',
  sha: '0123456789abcdef0123',
  footprint_bytes: 7 * 1024 ** 3,
  actor: 'gale',
  created_at: '2026-12-20T10:00:00Z',
  ...extra,
});

test('the panel shows the Run the route names, else the newest', () => {
  const runs = [run('01B'), run('01A')];
  assert.equal(pickRun(runs, undefined).id, '01B');
  assert.equal(pickRun(runs, '01A').id, '01A');
  assert.equal(pickRun(runs, '01Z').id, '01B', 'an unknown id falls back to the newest');
  assert.equal(pickRun([], undefined), null);
});

test("a Run's facts name its state, pass, revision and Footprint", () => {
  const facts = Object.fromEntries(runFacts(run('01B')).map((f) => [f.label, f.value]));
  assert.equal(facts.Status, 'Running (initial)');
  assert.equal(facts.Revision, '0123456789ab');
  assert.equal(facts.Footprint, '7 GiB');
  assert.equal(facts['Started by'], 'gale');
  const ended = Object.fromEntries(
    runFacts(run('01C', {
      state: 'settled', status: 'failed', live: false, reason: 'tests-failed',
      pr_url: 'https://github.com/acme/api/pull/9', exit_code: 0, ended_at: '2026-12-20T11:00:00Z',
    })).map((f) => [f.label, f.value]),
  );
  assert.equal(ended.Status, 'Failed');
  assert.equal(ended.Reason, 'tests-failed');
  assert.equal(ended.PR, 'https://github.com/acme/api/pull/9');
  assert.equal(ended['Exit code'], '0');
});

test('the log keeps lines by source, each toggled on its own', () => {
  assert.deepEqual(SOURCES.map(([id]) => id), ['output', 'report', 'pass']);
  const log = new LogLines();
  log.add('output', { stream: 'stdout', text: 'hello' });
  log.add('report', { text: '{"event":"box"}' });
  log.add('pass', { pass: 'fix-pass-1', text: 'agent says' });
  assert.deepEqual(log.visible().map((l) => [l.source, l.text, l.label]), [
    ['output', 'hello', ''],
    ['report', '{"event":"box"}', ''],
    ['pass', 'agent says', 'fix-pass-1'],
  ]);
  log.toggle('report');
  assert.deepEqual(log.visible().map((l) => l.source), ['output', 'pass']);
  assert.equal(log.shown('report'), false);
  log.toggle('report');
  assert.equal(log.visible().length, 3);
});

test('the log keeps at most its limit of lines, dropping the oldest', () => {
  const log = new LogLines(3);
  for (let i = 0; i < 5; i++) log.add('output', { stream: 'stdout', text: `l${i}` });
  assert.deepEqual(log.visible().map((l) => l.text), ['l2', 'l3', 'l4']);
});

test('the view sticks to the bottom unless scrolled up', () => {
  assert.equal(atBottom({ scrollTop: 600, clientHeight: 400, scrollHeight: 1000 }), true);
  assert.equal(atBottom({ scrollTop: 590, clientHeight: 400, scrollHeight: 1000 }), true, 'within a few px');
  assert.equal(atBottom({ scrollTop: 100, clientHeight: 400, scrollHeight: 1000 }), false);
});

test('a log stream is at /api/runs/{id}/log', () => {
  assert.equal(logUrl('01AB'), '/api/runs/01AB/log');
});

test('at most one log stream is open: opening another closes the first', () => {
  const streams = new LogStreams(FakeEventSource);
  const got = [];
  streams.open('01A', { line: (source, data) => got.push(['A', source, data.text]) });
  const a = FakeEventSource.all.at(-1);
  a.emit('output', { stream: 'stdout', text: 'one' }, 'stdout=4');
  streams.open('01B', { line: (source, data) => got.push(['B', source, data.text]) });
  const b = FakeEventSource.all.at(-1);
  assert.equal(a.closed, true);
  assert.equal(b.closed, false);
  assert.equal(streams.count, 1);
  a.emit('output', { stream: 'stdout', text: 'late' });
  b.emit('pass', { pass: 'initial', text: 'two' });
  assert.deepEqual(got, [['A', 'output', 'one'], ['B', 'pass', 'two']]);
});

test("a log stream closes at the Run's end, and when its viewer goes", () => {
  const streams = new LogStreams(FakeEventSource);
  let ended = 0;
  const close = streams.open('01C', { line() {}, end: () => ended++ });
  const c = FakeEventSource.all.at(-1);
  c.emit('end', {});
  assert.equal(c.closed, true);
  assert.equal(ended, 1);
  assert.equal(streams.count, 0);

  const closeD = streams.open('01D', { line() {} });
  const d = FakeEventSource.all.at(-1);
  close(); // a stale closer leaves the newer stream alone
  assert.equal(d.closed, false);
  closeD();
  assert.equal(d.closed, true);
  assert.equal(streams.count, 0);
});

// Run controls (R-RUN-6, R-WEB-3, R-WEB-4): only what the status allows.

const { controlsFor, CONTROL_LABELS, control } = await import('../web/runs.js');

test('an eligible item with no Run offers Run next', () => {
  assert.deepEqual(controlsFor({ status: 'eligible', number: 7 }, null, null), ['run_next']);
  assert.deepEqual(controlsFor({ status: 'recover', number: 7 }, null, null), ['run_next']);
  assert.deepEqual(controlsFor({ status: 'touch_gated', number: 7 }, null, null), ['run_next']);
  assert.deepEqual(controlsFor({ status: 'blocked', number: 7 }, null, null), []);
});

test('a live Run offers the controls its snapshot lists', () => {
  const live = run('01B', { controls: ['stop', 'cancel'] });
  assert.deepEqual(controlsFor({ status: 'running', run: '01B' }, live, live), ['stop', 'cancel']);
  const cancelling = run('01B', { status: 'cancelling', controls: ['force_kill'] });
  assert.deepEqual(controlsFor({ status: 'cancelling', run: '01B' }, cancelling, cancelling), ['force_kill']);
  assert.equal(CONTROL_LABELS.force_kill, 'Force kill');
});

test("an ended Run's row offers its controls even before its Run is loaded", () => {
  const item = { status: 'failed', number: 7, run: '01A', controls: ['retry', 'recover'] };
  assert.deepEqual(controlsFor(item, null, null), ['retry', 'recover']);
});

test('Retry is offered only on the latest Run', () => {
  const failed = run('01A', { live: false, status: 'failed', controls: ['retry'] });
  assert.deepEqual(controlsFor(undefined, failed, failed), ['retry']);
  const newer = run('01B', { live: false, status: 'complete', controls: [] });
  assert.deepEqual(controlsFor(undefined, failed, newer), []);
});

test('Recover is offered only on the latest Run, and POSTs to its endpoint', async () => {
  const failed = run('01A', { live: false, status: 'failed', controls: ['retry', 'recover'] });
  assert.deepEqual(controlsFor(undefined, failed, failed), ['retry', 'recover']);
  const newer = run('01B', { live: false, status: 'complete', controls: [] });
  assert.deepEqual(controlsFor(undefined, failed, newer), []);
  assert.equal(CONTROL_LABELS.recover, 'Recover');
  const calls = [];
  globalThis.fetch = async (url, init) => {
    calls.push([init.method, url]);
    return { ok: true, status: 202, json: async () => ({}) };
  };
  await control('recover', { consumer: 'api', issue: 7, run: '01A' });
  assert.deepEqual(calls, [['POST', '/api/runs/01A/recover']]);
});

test('each control POSTs to its endpoint', async () => {
  const calls = [];
  globalThis.fetch = async (url, init) => {
    calls.push([init.method, url, init.body]);
    return { ok: true, status: 202, json: async () => ({}) };
  };
  await control('stop', { consumer: 'api', issue: 7, run: '01B' });
  await control('force_kill', { consumer: 'api', issue: 7, run: '01B' });
  await control('retry', { consumer: 'api', issue: 7, run: '01B' });
  await control('run_next', { consumer: 'a b', issue: 7, kind: 'research' });
  assert.deepEqual(calls, [
    ['POST', '/api/runs/01B/stop', undefined],
    ['POST', '/api/runs/01B/force-kill', undefined],
    ['POST', '/api/runs/01B/retry', undefined],
    ['POST', '/api/consumers/a%20b/run-next', '{"issue":7,"kind":"research"}'],
  ]);
  globalThis.fetch = async () => ({
    ok: false,
    status: 409,
    json: async () => ({ error: { code: 'pid_mismatch', message: 'gale sent nothing.' } }),
  });
  await assert.rejects(control('stop', { run: '01B' }), /gale sent nothing/);
});
