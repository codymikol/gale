// store.js and the element lifecycle (R-WEB-8), under Node's test runner
// with a fake EventSource and just enough DOM for GaleElement.
// Run by `cargo test --test web_js`, or directly: node --test crates/gale/web-tests/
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
  /** Delivers an SSE event as the browser would. */
  emit(type, data, id = '') {
    this.dispatchEvent(Object.assign(new Event(type), { data: JSON.stringify(data), lastEventId: id }));
  }
  close() {
    this.closed = true;
  }
}

globalThis.EventSource = FakeEventSource;
globalThis.CSSStyleSheet ??= class { replaceSync() {} };
globalThis.HTMLElement ??= class {
  attachShadow() {
    this.shadowRoot = { adoptedStyleSheets: [] };
    return this.shadowRoot;
  }
};

const { Store, store } = await import('../web/store.js');
const { GaleElement } = await import('../web/components/base.js');

const latest = () => FakeEventSource.all.at(-1);

test('the store opens one EventSource on /api/events when first subscribed', () => {
  const s = new Store();
  assert.equal(FakeEventSource.all.filter((e) => e.url === '/api/events').length, 0);
  const off1 = s.subscribe('status', () => {});
  const off2 = s.subscribe('run', () => {});
  const sources = FakeEventSource.all.filter((e) => e.url === '/api/events');
  assert.equal(sources.length, 1);
  off1();
  off2();
});

test('snapshots are cached, keyed by their resource', () => {
  const s = new Store();
  s.subscribe('run', () => {});
  const es = latest();
  es.emit('status', { version: '1' }, '1');
  es.emit('run', { id: 'A', state: 'running' }, '2');
  es.emit('run', { id: 'B', state: 'starting' }, '3');
  es.emit('run', { id: 'A', state: 'stopping' }, '4');
  es.emit('consumer', { name: 'api', conditions: [] }, '5');

  assert.deepEqual(s.get('status'), { version: '1' });
  assert.deepEqual(s.get('run', 'A'), { id: 'A', state: 'stopping' });
  assert.deepEqual(s.all('run').map((r) => r.id).sort(), ['A', 'B']);
  assert.deepEqual(s.get('consumer', 'api'), { name: 'api', conditions: [] });
});

test('a reset drops the cache and tells listeners', () => {
  const s = new Store();
  let resets = 0;
  s.addEventListener('reset', () => resets++);
  s.subscribe('run', () => {});
  const es = latest();
  es.emit('run', { id: 'A' }, '1');

  es.emit('reset', {});

  assert.equal(resets, 1);
  assert.deepEqual(s.all('run'), []);
});

test('a new subscriber gets what is already cached', () => {
  const s = new Store();
  s.subscribe('status', () => {});
  latest().emit('status', { version: '1' }, '1');

  const seen = [];
  s.subscribe('status', (snap) => seen.push(snap));

  assert.deepEqual(seen, [{ version: '1' }]);
});

test('an element subscribed via the store updates on events and stops when disconnected', () => {
  class TestElement extends GaleElement {
    seen = [];
    subscribe() {
      this.listen('status', (s) => this.seen.push(s.version));
    }
  }
  const el = new TestElement();

  el.connectedCallback();
  const es = FakeEventSource.all.find((e) => e.url === '/api/events' && store.source === e);
  assert.ok(es, 'the shared store opened its EventSource');
  es.emit('status', { version: '1' }, '1');
  es.emit('status', { version: '2' }, '2');
  assert.deepEqual(el.seen, ['1', '2']);

  el.disconnectedCallback();
  es.emit('status', { version: '3' }, '3');
  assert.deepEqual(el.seen, ['1', '2']);

  el.connectedCallback();
  assert.deepEqual(el.seen, ['1', '2', '3'], 'reconnecting picks up the cached snapshot');
  el.disconnectedCallback();
});
