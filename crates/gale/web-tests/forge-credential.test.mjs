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

await import('../web/components/gale-forges.js');

const app = {
  name: 'github',
  credential: {
    kind: 'app', app_id: 7, status: 'ok', bot: 'gale-app[bot]',
    installations: [{ id: 1, owner: 'acme', token: 'ok' }],
  },
};

test('Settings → Forges shows the github Forge’s credential', () => {
  const settings = new (elements.get('gale-forges'))();
  settings.connectedCallback();

  stream.emit('forge', app);
  stream.emit('forge', { name: 'other', credential: { kind: 'token', status: 'failed' } });

  assert.match(settings.shadowRoot.querySelector('.credential').innerHTML, /GitHub App 7/);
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

function consumerPage(consumer) {
  stream.emit('consumer', { forge: 'github', clone: {}, repo: `acme/${consumer.name}`, ...consumer });
  const detail = new (elements.get('gale-consumer-detail'))();
  detail.setAttribute('name', consumer.name);
  detail.connectedCallback();
  return detail;
}

test('a Consumer’s page links to its Forge in the ledger', () => {
  const detail = consumerPage({ name: 'linked', forge: 'my forge' });

  const link = detail.shadowRoot.querySelector('.forge-link');
  assert.equal(link.textContent, 'my forge');
  assert.equal(link.href, '#settings=forges&forge=my%20forge');
  detail.disconnectedCallback();
});

test('a Consumer’s page names its own GH_TOKEN as the token Secret that applies', () => {
  const detail = consumerPage({ name: 'own' });

  stream.emit('secrets', { scope: 'consumer:own', entries: [{ name: 'GH_TOKEN' }] });

  assert.equal(detail.shadowRoot.querySelector('.token').textContent, 'Token Secret: GH_TOKEN, this Consumer’s own.');
  detail.disconnectedCallback();
});

test('a Consumer’s page names the Forge’s GH_TOKEN when it is the one that applies', () => {
  const detail = consumerPage({ name: 'inheriting', repo: 'other/inheriting' });

  stream.emit('secrets', { scope: 'forge:github', entries: [{ name: 'GH_TOKEN' }] });

  assert.equal(detail.shadowRoot.querySelector('.token').textContent, 'Token Secret: GH_TOKEN, the GitHub Forge’s.');
  detail.disconnectedCallback();
});

test('a Consumer’s page says no token Secret applies under an App installation or with none', () => {
  const installed = consumerPage({ name: 'installed', repo: 'acme/installed' });
  const bare = consumerPage({ name: 'bare', repo: 'other/bare' });
  stream.emit('secrets', { scope: 'forge:github', entries: [] });
  stream.emit('forge', app);

  for (const detail of [installed, bare]) {
    assert.equal(detail.shadowRoot.querySelector('.token').textContent, 'Token Secret: none applies.');
    detail.disconnectedCallback();
  }
});
