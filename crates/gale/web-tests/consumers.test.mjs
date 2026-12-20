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

const { parseRepo, firstCondition, actionLine, removeStep } = await import('../web/consumers.js');
const { Store } = await import('../web/store.js');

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
