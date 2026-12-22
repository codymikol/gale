// Consumers in the web app (R-WEB-2, R-WEB-4): the Add form's repo check,
// the header's first condition, the timeline's words, two-step Remove, and
// the store dropping a removed Consumer. Run by `cargo test --test web_js`.
import { test } from 'node:test';
import assert from 'node:assert/strict';

class FakeEventSource extends EventTarget {
  emit(type, data) {
    this.dispatchEvent(Object.assign(new Event(type), { data: JSON.stringify(data) }));
  }
}
globalThis.EventSource = FakeEventSource;

const { parseRepo, repoUrl, issueUrl, firstCondition, actionLine, removeStep } = await import('../web/consumers.js');
const { Store } = await import('../web/store.js');

test('a repo links to its GitHub page, and a missing one to nothing', () => {
  assert.equal(repoUrl('acme/api'), 'https://github.com/acme/api');
  assert.equal(repoUrl(undefined), null);
});

test('an issue links to its GitHub page under the repo', () => {
  assert.equal(issueUrl('acme/api', 70), 'https://github.com/acme/api/issues/70');
  assert.equal(issueUrl(undefined, 70), null);
});

test('the Add form takes owner/name, or a GitHub URL, and nothing else', () => {
  assert.equal(parseRepo('acme/api'), 'acme/api');
  assert.equal(parseRepo('  acme/api.git '), 'acme/api');
  assert.equal(parseRepo('https://github.com/acme/api'), 'acme/api');
  assert.equal(parseRepo('api'), null);
  assert.equal(parseRepo('acme/'), null);
  assert.equal(parseRepo('a/b/c'), null);
  assert.equal(parseRepo('ac me/api'), null);
});

test('a Consumer header shows its first condition as a sentence', () => {
  const consumer = {
    name: 'api',
    conditions: [
      { code: 'add_failed', sentence: 'Adding it failed: main has no flake.nix at its root.' },
      { code: 'other', sentence: 'Second.' },
    ],
  };
  assert.deepEqual(firstCondition(consumer), {
    code: 'add_failed',
    sentence: 'Adding it failed: main has no flake.nix at its root.',
    attention: true,
  });
  assert.equal(firstCondition({ conditions: [{ code: 'cloning', sentence: 'gale is cloning acme/api.' }] }).attention, false);
  assert.equal(firstCondition({ conditions: [] }), null);
});

test('timeline lines name who acted', () => {
  assert.equal(
    actionLine({ actor: 'operator', detail: 'Added acme/api as the Consumer api.' }),
    'You: Added acme/api as the Consumer api.',
  );
  assert.equal(actionLine({ actor: 'gale', detail: 'Launched a Run.' }), 'gale: Launched a Run.');
});

test('Remove takes two steps', () => {
  assert.equal(removeStep('idle', 'click'), 'confirm');
  assert.equal(removeStep('confirm', 'cancel'), 'idle');
  assert.equal(removeStep('confirm', 'click'), 'removing');
  assert.equal(removeStep('removing', 'failed'), 'confirm');
});

test('the store drops a removed Consumer and tells its listeners', () => {
  const s = new Store();
  const seen = [];
  s.subscribe('consumer', (c) => seen.push(c));
  s.source.emit('consumer', { name: 'api', conditions: [] });
  s.source.emit('consumer', { name: 'web', conditions: [] });
  s.source.emit('consumer', { name: 'api', removed: true });
  assert.deepEqual(s.all('consumer').map((c) => c.name), ['web']);
  assert.equal(s.get('consumer', 'api'), undefined);
  assert.deepEqual(seen.at(-1), { name: 'api', removed: true });
});

const { prepareFacts, canRetryPrepare } = await import('../web/consumers.js');

test('the panel facts name the Prepared revision, tip, spindrift release and Footprint', () => {
  const consumer = {
    clone: { tip: 'b'.repeat(40) },
    prepared: {
      sha: 'a'.repeat(40),
      release: 'v0.41.0',
      untested: true,
      memory_limit_bytes: 5 * 1024 ** 3,
      memory_limit_assumed: true,
      footprint_bytes: 6 * 1024 ** 3,
    },
    prepare: { sha: 'b'.repeat(40), state: 'failed', attempts: 4, reason: 'spindrift build failed: boom' },
  };
  assert.deepEqual(prepareFacts(consumer), [
    { label: 'Prepared revision', value: 'aaaaaaaaaaaa' },
    { label: 'Tip', value: 'bbbbbbbbbbbb, failed Prepare' },
    { label: 'spindrift', value: 'v0.41.0' },
    { label: 'Footprint', value: '6 GiB: 5 GiB assumed memory limit plus the per-Run overhead' },
  ]);
  assert.equal(canRetryPrepare(consumer), true);
});

test('a Consumer with nothing Prepared yet shows the tip being Prepared', () => {
  const consumer = { clone: { tip: 'c'.repeat(40) }, prepared: null, prepare: { sha: 'c'.repeat(40), state: 'building', attempts: 0 } };
  assert.deepEqual(prepareFacts(consumer), [
    { label: 'Prepared revision', value: 'none yet' },
    { label: 'Tip', value: 'cccccccccccc, building' },
  ]);
  assert.equal(canRetryPrepare(consumer), false);
});

test('a Prepared tip says so, and a failed tip is an attention condition', () => {
  const sha = 'd'.repeat(40);
  const facts = prepareFacts({
    clone: { tip: sha },
    prepared: { sha, release: 'v0.39.1', untested: false, memory_limit_bytes: 6 * 1024 ** 3, memory_limit_assumed: false, footprint_bytes: 7 * 1024 ** 3 },
    prepare: null,
  });
  assert.deepEqual(facts[1], { label: 'Tip', value: 'dddddddddddd, Prepared' });
  assert.deepEqual(facts[2], { label: 'spindrift', value: 'v0.39.1' });
  assert.equal(facts[3].value, '7 GiB: 6 GiB memory limit plus the per-Run overhead');
  assert.equal(firstCondition({ conditions: [{ code: 'tip_failed', sentence: 'x' }] }).attention, true);
  assert.equal(firstCondition({ conditions: [{ code: 'secrets_unavailable', sentence: 'x' }] }).attention, true);
});

test('Most Runs at once is empty for no limit or a whole number of at least 1', async () => {
  const { parseCap } = await import('../web/consumers.js');
  assert.deepEqual(parseCap(''), { cap: null });
  assert.deepEqual(parseCap(' 2 '), { cap: 2 });
  assert.match(parseCap('0').error, /at least 1/);
  assert.match(parseCap('1.5').error, /whole number/);
});

test('a header counts live Runs against the cap', async () => {
  const { runsLine } = await import('../web/consumers.js');
  const queue = { items: [{ number: 1, run: 'A' }, { number: 2 }, { number: 3, run: 'B' }] };
  assert.equal(runsLine({ cap: 2 }, queue), '2 of 2 Runs');
  assert.equal(runsLine({ cap: 1 }, { items: [] }), '0 of 1 Run');
  assert.equal(runsLine({ cap: null }, queue), '2 Runs');
  assert.equal(runsLine({ cap: null }, { items: [{ run: 'A' }] }), '1 Run');
});
