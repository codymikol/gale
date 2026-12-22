// The Queue in the web app (R-WEB-1, R-WEB-3): status groups, the state
// filter's counts, the text filter, and a row's words. Run by
// `cargo test --test web_js`.
import { test } from 'node:test';
import assert from 'node:assert/strict';

const { GROUPS, groupOf, markOf, rowLine, age, matches, counts, visible, Filters } = await import(
  '../web/queue.js'
);

const api = { name: 'api', repo: 'acme/api' };
const web = { name: 'web', repo: 'acme/web' };
const item = (number, status, extra = {}) => ({
  number,
  title: `Issue ${number}`,
  kind: 'dispatch',
  status,
  reason: 'Queued for dispatch.',
  blockers: [],
  updated_at: '2026-12-20T10:00:00Z',
  ...extra,
});

test('the state filter offers every group, All first', () => {
  assert.deepEqual(
    GROUPS.map(([, label]) => label),
    ['All', 'Needs attention', 'Running', 'Queued', 'Blocked'],
  );
});

test('statuses fall in the groups R-WEB-3 lists', () => {
  assert.equal(groupOf('eligible'), 'queued');
  assert.equal(groupOf('recover'), 'queued');
  assert.equal(groupOf('blocked'), 'blocked');
  assert.equal(groupOf('touch-gated'), 'blocked');
  assert.equal(groupOf('stranded'), 'attention');
  assert.equal(groupOf('running'), 'running');
});

test('ended statuses fall in no narrower group, so only All shows them', () => {
  for (const s of ['complete', 'declined', 'cancelled']) {
    assert.ok(!GROUPS.some(([id]) => id !== 'all' && id === groupOf(s)));
    assert.equal(markOf(s), 'done');
  }
  assert.equal(markOf('running'), 'running');
  assert.equal(groupOf('mystery'), 'queued');
});

test('a row says its status and reason in words', () => {
  assert.equal(rowLine(item(1, 'eligible')), 'Queued · Queued for dispatch.');
  assert.equal(
    rowLine(item(2, 'blocked', { reason: 'Blocked by #10.', blockers: ['#10'] })),
    'Blocked · Blocked by #10.',
  );
});

test('age is short and coarse', () => {
  const now = Date.parse('2026-12-20T12:00:00Z');
  assert.equal(age('2026-12-20T11:59:30Z', now), 'now');
  assert.equal(age('2026-12-20T11:55:00Z', now), '5m');
  assert.equal(age('2026-12-20T09:00:00Z', now), '3h');
  assert.equal(age('2026-12-17T12:00:00Z', now), '3d');
});

test('the text filter matches number, title, Consumer or repo, ignoring case', () => {
  const i = item(42, 'eligible', { title: 'Add a Health check' });
  assert.ok(matches(i, api, ''));
  assert.ok(matches(i, api, 'health'));
  assert.ok(matches(i, api, '#42'));
  assert.ok(matches(i, api, '42'));
  assert.ok(matches(i, api, 'acme/API'));
  assert.ok(!matches(i, api, 'deploy'));
});

test('counts follow the text filter, and visible rows follow both filters', () => {
  const queues = new Map([
    ['api', { consumer: 'api', items: [item(1, 'eligible'), item(2, 'blocked'), item(3, 'recover')] }],
    ['web', { consumer: 'web', items: [item(4, 'eligible', { title: 'Deploy' })] }],
  ]);
  const consumers = [api, web];
  assert.deepEqual(counts(consumers, queues, ''), {
    all: 4, attention: 0, running: 0, queued: 3, blocked: 1,
  });
  assert.deepEqual(counts(consumers, queues, 'deploy'), {
    all: 1, attention: 0, running: 0, queued: 1, blocked: 0,
  });
  assert.deepEqual(visible(api, queues.get('api'), 'blocked', '').map((i) => i.number), [2]);
  assert.deepEqual(visible(api, queues.get('api'), 'all', '').map((i) => i.number), [1, 2, 3]);
  assert.deepEqual(visible(web, undefined, 'all', ''), []);
});

test('closed issues are hidden everywhere; open ended ones show under All only', () => {
  const queues = new Map([
    ['api', { consumer: 'api', items: [
      item(1, 'eligible'),
      item(2, 'running'),
      item(3, 'complete'),
      item(4, 'declined', { closed: true }),
      item(5, 'eligible', { closed: true }),
      item(6, 'cancelled'),
    ] }],
  ]);
  const q = queues.get('api');
  const c = counts([api], queues, '');
  assert.deepEqual(c, { all: 4, attention: 0, running: 1, queued: 1, blocked: 0 });
  assert.deepEqual(visible(api, q, 'all', '').map((i) => i.number), [1, 2, 3, 6]);
  assert.deepEqual(visible(api, q, 'queued', '').map((i) => i.number), [1]);
  for (const [id] of GROUPS.slice(1)) {
    assert.ok(visible(api, q, id, '').every((i) => !i.closed && !['complete', 'cancelled'].includes(i.status)));
  }
});

test('the filters remember the choice and say when it changes', () => {
  const f = new Filters();
  assert.equal(f.group, 'all');
  let seen = 0;
  f.addEventListener('change', () => seen++);
  f.set({ group: 'blocked' });
  f.set({ text: 'api' });
  f.set({ text: 'api' });
  assert.equal(f.group, 'blocked');
  assert.equal(f.text, 'api');
  assert.equal(seen, 2);
});
