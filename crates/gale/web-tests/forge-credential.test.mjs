// The views of the GitHub credential read it from the `github` Forge's
// snapshot (R-WEB-5). Run by `cargo test --test web_js`.
import { test } from 'node:test';
import assert from 'node:assert/strict';

// Only as much DOM as the renders touch: every selector finds a part, the
// same one each time.
function part() {
  const parts = new Map();
  return {
    innerHTML: '',
    querySelector(s) {
      return parts.get(s) ?? parts.set(s, part()).get(s);
    },
    querySelectorAll: () => [],
    addEventListener() {},
    getAttribute: () => null,
    setAttribute() {},
  };
}
globalThis.HTMLElement = class {
  #attributes = new Map();
  attachShadow() {
    this.shadowRoot = part();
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
globalThis.fetch = async () => ({ ok: true, json: async () => ({ actions: [] }) });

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

await import('../web/components/gale-github-settings.js');

const app = {
  name: 'github',
  credential: {
    kind: 'app', app_id: 7, status: 'ok', bot: 'gale-app[bot]',
    installations: [{ id: 1, owner: 'acme', token: 'ok' }],
  },
};

test('Settings → GitHub shows the github Forge’s credential', () => {
  const settings = new (elements.get('gale-github-settings'))();
  settings.connectedCallback();

  stream.emit('forge', app);
  stream.emit('forge', { name: 'other', credential: { kind: 'token', status: 'failed' } });

  assert.match(settings.shadowRoot.querySelector('.facts').innerHTML, /GitHub App 7/);
  settings.disconnectedCallback();
});

await import('../web/components/gale-consumer-detail.js');

test('a Consumer’s page reads its App installation off the github Forge', () => {
  stream.emit('consumer', { name: 'api', repo: 'acme/api', clone: {} });
  const detail = new (elements.get('gale-consumer-detail'))();
  detail.setAttribute('name', 'api');
  detail.connectedCallback();

  stream.emit('forge', app);

  assert.match(detail.shadowRoot.querySelector('.forge').textContent, /gale-app\[bot\]/);
  detail.disconnectedCallback();
});
