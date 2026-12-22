// The Run page's header links to the forge (R-WEB-4). Run by
// `cargo test --test web_js`.
import { test } from 'node:test';
import assert from 'node:assert/strict';

// Only as much DOM as the header's render touches.
globalThis.HTMLElement = class {
  #attributes = new Map();
  attachShadow() {
    const parts = new Map();
    this.shadowRoot = {
      querySelector: (s) => parts.get(s) ?? parts.set(s, { innerHTML: '' }).get(s),
      querySelectorAll: () => [],
    };
    return this.shadowRoot;
  }
  getAttribute(name) {
    return this.#attributes.get(name) ?? null;
  }
  setAttribute(name, value) {
    this.#attributes.set(name, String(value));
  }
};
globalThis.CSSStyleSheet = class {
  replaceSync() {}
};
const elements = new Map();
globalThis.customElements = { define: (name, element) => elements.set(name, element) };

let stream;
globalThis.EventSource = class extends EventTarget {
  constructor() {
    super();
    stream = this;
  }
};
const emit = (type, data) => stream.dispatchEvent(Object.assign(new Event(type), { data: JSON.stringify(data) }));

await import('../web/components/gale-issue-detail.js');

function page(consumer, issue) {
  const el = new (elements.get('gale-issue-detail'))();
  el.setAttribute('consumer', consumer);
  el.setAttribute('issue', issue);
  el.render();
  el.subscribe();
  return () => el.shadowRoot.querySelector('.top').innerHTML;
}

test('the issue number links to the GitHub issue once the Consumer arrives', () => {
  const header = page('api', 70);
  emit('consumer', { name: 'api', repo: 'acme/api' });
  assert.match(header(), /<h2><a class="num" href="https:\/\/github\.com\/acme\/api\/issues\/70" target="_blank" rel="noopener">#70<\/a>/);
});

test('the Consumer name links to its GitHub repo', () => {
  const header = page('web', 3);
  emit('consumer', { name: 'web', repo: 'acme/web' });
  assert.match(header(), /<p class="muted"><a href="https:\/\/github\.com\/acme\/web" target="_blank" rel="noopener">web<\/a><\/p>/);
});

test('a removed Consumer leaves the number and name as plain text', () => {
  const header = page('gone', 5);
  emit('consumer', { name: 'gone', repo: 'acme/gone' });
  emit('consumer', { name: 'gone', removed: true });
  assert.match(header(), /<h2><span class="num">#5<\/span><\/h2>\s*<p class="muted">gone<\/p>/);
});

test('a Consumer event with an unchanged repo leaves the header alone', () => {
  const el = new (elements.get('gale-issue-detail'))();
  el.setAttribute('consumer', 'same');
  el.setAttribute('issue', 8);
  el.render();
  el.subscribe();
  emit('consumer', { name: 'same', repo: 'acme/same' });
  // Stands for the focused link a rebuild would drop.
  el.shadowRoot.querySelector('.top').innerHTML = 'untouched';
  emit('consumer', { name: 'same', repo: 'acme/same', tip: 'abc' });
  assert.equal(el.shadowRoot.querySelector('.top').innerHTML, 'untouched');
});
