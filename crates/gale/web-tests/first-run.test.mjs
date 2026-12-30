// The empty app (R-WEB-9) reads the gale credential from the `github` Forge's
// snapshot. Run by `cargo test --test web_js`.
import { test } from 'node:test';
import assert from 'node:assert/strict';

// Only as much DOM as the screen's render touches.
globalThis.HTMLElement = class {
  attachShadow() {
    this.shadowRoot = { innerHTML: '', querySelectorAll: () => [] };
    return this.shadowRoot;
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
  emit(type, data) {
    this.dispatchEvent(Object.assign(new Event(type), { data: JSON.stringify(data) }));
  }
};

await import('../web/components/gale-first-run.js');

test('the first-run screen follows the github Forge’s credential', () => {
  const screen = new (elements.get('gale-first-run'))();
  screen.connectedCallback();
  stream.emit('status', { hosts: [] });
  assert.match(screen.shadowRoot.innerHTML, /First, give gale a GitHub credential/);

  stream.emit('forge', { name: 'github', health: 'no_consumers', credential: { kind: 'token', status: 'ok' } });
  stream.emit('forge', { name: 'other', credential: { kind: 'token', status: 'failed' } });

  assert.match(screen.shadowRoot.innerHTML, /Add your first Consumer/);
});
