// Browser notifications and tab signals (R-NOT-2, R-NOT-3, AC 15), under
// Node's test runner with a fake Notification and storage.
import { test } from 'node:test';
import assert from 'node:assert/strict';

const { Notifier, titleText, faviconHref, attentionCount, loadPrefs, savePrefs } =
  await import('../web/notices.js');

class MemoryStorage {
  #m = new Map();
  getItem(k) { return this.#m.has(k) ? this.#m.get(k) : null; }
  setItem(k, v) { this.#m.set(k, String(v)); }
  removeItem(k) { this.#m.delete(k); }
}

/** A Notification API whose permission and shown notifications we see. */
function fakeNotification(permission = 'granted') {
  const shown = [];
  class N {
    static permission = permission;
    constructor(title, options) {
      this.title = title;
      this.options = options;
      this.closed = false;
      shown.push(this);
    }
    close() { this.closed = true; }
  }
  return { N, shown };
}

function fakeWindow() {
  return { focused: 0, location: { hash: '' }, focus() { this.focused++; } };
}

const ending = (id) => ({ id, level: 'ending', subject: `issue=api/${id}&run=r${id}`, text: `api #${id} ended complete.`, at: 'x' });
const problem = (id) => ({ id, level: 'problem', subject: 'consumer=api', text: 'api: Unhealthy.', at: 'x' });
const snap = (...notices) => ({ notices: [...notices].sort((a, b) => b.id - a.id) });

function notifier({ storage = new MemoryStorage(), permission = 'granted' } = {}) {
  const { N, shown } = fakeNotification(permission);
  const timers = [];
  const win = fakeWindow();
  const n = new Notifier({ storage, Notification: N, win, setTimeout: (fn, ms) => timers.push({ fn, ms }) });
  return { n, shown, timers, win, storage };
}

test('the first snapshot a browser sees replays nothing', () => {
  const { n, shown } = notifier();
  n.onSnapshot(snap(ending(1), problem(2)));
  assert.equal(shown.length, 0);
});

test('a Run ending raises one quiet notification that dismisses itself', () => {
  const { n, shown, timers } = notifier();
  n.onSnapshot(snap(ending(1)));
  n.onSnapshot(snap(ending(1), ending(2)));
  assert.equal(shown.length, 1);
  const [note] = shown;
  assert.equal(note.options.tag, '2');
  assert.equal(note.options.silent, true);
  assert.ok(!note.options.requireInteraction);
  assert.equal(note.options.body, 'api #2 ended complete.');
  assert.equal(timers.length, 1);
  timers[0].fn();
  assert.equal(note.closed, true);
  // The same snapshot again (a reconnect) raises nothing.
  n.onSnapshot(snap(ending(1), ending(2)));
  assert.equal(shown.length, 1);
});

test('a problem stays until dismissed and a click opens its panel', () => {
  const { n, shown, timers, win } = notifier();
  n.onSnapshot(snap());
  n.onSnapshot(snap(problem(3)));
  assert.equal(shown.length, 1);
  const [note] = shown;
  assert.equal(note.options.requireInteraction, true);
  assert.ok(!note.options.silent);
  assert.equal(timers.length, 0);
  note.onclick();
  assert.equal(win.focused, 1);
  assert.equal(win.location.hash, 'consumer=api');
  assert.equal(note.closed, true);
});

test('a page reload replays neither', () => {
  const storage = new MemoryStorage();
  const first = notifier({ storage });
  first.n.onSnapshot(snap());
  first.n.onSnapshot(snap(ending(1), problem(2)));
  assert.equal(first.shown.length, 2);
  const reloaded = notifier({ storage });
  reloaded.n.onSnapshot(snap(ending(1), problem(2)));
  assert.equal(reloaded.shown.length, 0);
  reloaded.n.onSnapshot(snap(ending(1), problem(2), ending(3)));
  assert.equal(reloaded.shown.length, 1);
  assert.equal(reloaded.shown[0].options.tag, '3');
});

test('the toggles and the permission decide what is shown', () => {
  const storage = new MemoryStorage();
  savePrefs({ problems: true, endings: false }, storage);
  const { n, shown } = notifier({ storage });
  n.onSnapshot(snap());
  n.onSnapshot(snap(ending(1), problem(2)));
  assert.deepEqual(shown.map((s) => s.options.tag), ['2']);

  const denied = notifier({ permission: 'default' });
  denied.n.onSnapshot(snap());
  denied.n.onSnapshot(snap(problem(1)));
  assert.equal(denied.shown.length, 0);
  // Not shown is still seen: turning notifications on later replays nothing.
  assert.equal(denied.storage.getItem('gale.notify.last'), '1');
});

test('preferences default to both on and survive a round trip', () => {
  const storage = new MemoryStorage();
  assert.deepEqual(loadPrefs(storage), { problems: true, endings: true });
  savePrefs({ problems: false, endings: true }, storage);
  assert.deepEqual(loadPrefs(storage), { problems: false, endings: true });
  storage.setItem('gale.notify', 'not json');
  assert.deepEqual(loadPrefs(storage), { problems: true, endings: true });
});

test('This browser: Save changes waits for a change; the permission in words', async () => {
  const { browserChanged, permissionText } = await import('../web/notices.js');
  const saved = { theme: 'system', problems: true, endings: true };
  assert.equal(browserChanged(saved, { ...saved }), false);
  assert.equal(browserChanged(saved, { ...saved, theme: 'dark' }), true);
  assert.equal(browserChanged(saved, { ...saved, endings: false }), true);
  assert.match(permissionText('granted'), /on/);
  assert.match(permissionText('denied'), /blocked/);
  assert.match(permissionText('default'), /Allow/);
  assert.match(permissionText('unsupported'), /cannot/);
});

test('the tab title and favicon show the Needs attention count', () => {
  assert.equal(titleText(0), 'gale');
  assert.equal(titleText(3), '(3) gale');
  const consumers = [{ name: 'api', repo: 'acme/api' }, { name: 'web', repo: 'acme/web' }];
  const queues = new Map([
    ['api', { items: [{ number: 1, title: 'a', status: 'stranded' }, { number: 2, title: 'b', status: 'eligible' }] }],
    ['web', { items: [{ number: 3, title: 'c', status: 'failed' }] }],
  ]);
  assert.equal(attentionCount(consumers, queues), 2);
  const plain = decodeURIComponent(faviconHref(0));
  const marked = decodeURIComponent(faviconHref(2));
  assert.ok(plain.startsWith('data:image/svg+xml,'));
  assert.notEqual(plain, marked);
  assert.ok(marked.includes('>2<'), marked);
  assert.ok(decodeURIComponent(faviconHref(120)).includes('>99+<'));
});
