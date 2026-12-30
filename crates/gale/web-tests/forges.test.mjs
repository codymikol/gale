// Settings → Forges (R-WEB-5): the ledger of Forges and the chosen Forge's
// detail. Run by `cargo test --test web_js`.
import { test } from 'node:test';
import assert from 'node:assert/strict';

// Only as much DOM as the renders touch: every selector finds a part, the
// same one each time.
function part() {
  const parts = new Map();
  const listeners = {};
  return {
    innerHTML: '',
    textContent: '',
    hidden: false,
    listeners,
    elements: new Proxy({}, { get: () => ({ value: '' }) }),
    querySelector(s) {
      if (s === 'form' && !this.innerHTML.includes('<form')) return null;
      return parts.get(s) ?? parts.set(s, part()).get(s);
    },
    querySelectorAll: () => [],
    addEventListener(type, fn) {
      listeners[type] = fn;
    },
  };
}
globalThis.HTMLElement = class {
  #attributes = new Map();
  isConnected = false;
  attachShadow() {
    this.shadowRoot = part();
    return this.shadowRoot;
  }
  getAttribute(name) {
    return this.#attributes.get(name) ?? null;
  }
  setAttribute(name, value) {
    const old = this.getAttribute(name);
    this.#attributes.set(name, String(value));
    this.attributeChangedCallback?.(name, old, String(value));
  }
  removeAttribute(name) {
    const old = this.getAttribute(name);
    if (!this.#attributes.delete(name)) return;
    this.attributeChangedCallback?.(name, old, null);
  }
};
globalThis.CSSStyleSheet = class {
  replaceSync() {}
};
const elements = new Map();
globalThis.customElements = { define: (name, element) => elements.set(name, element) };
globalThis.fetch = async () => ({ ok: true, json: async () => ({}) });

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

const forges = await import('../web/forges.js');
await import('../web/components/gale-forges.js');

const forge = (over = {}) => ({
  name: 'github', base_url: 'https://github.com', health: 'polling', consumers: 1,
  interval_seconds: 60, stretched: false, shared_token: false,
  credential: { kind: 'token', from: 'command', command: 'gh auth token', status: 'ok' },
  poll: { state: 'ok', polled_at: null },
  ...over,
});

test('a Forge needs attention when it has Consumers and its credential is failing or it is down', () => {
  assert.equal(forges.attentionText([forge(), forge({ health: 'no_consumers', consumers: 0 })]), '');
  assert.equal(forges.attentionText([forge({ health: 'credential_failing', consumers: 0 })]), '');
  assert.equal(forges.attentionText([forge({ health: 'credential_failing' }), forge()]), '1 Forge needs attention.');
  assert.equal(forges.attentionText([forge({ health: 'credential_failing' }), forge({ health: 'down' })]), '2 Forges need attention.');
});

test('the detail opens on the Forge the route names, else one with a problem, else github', () => {
  const list = [
    forge({ name: 'codeberg', health: 'credential_failing' }),
    forge({ name: 'attic' }),
    forge(),
  ];
  assert.equal(forges.opensOn(list, 'attic'), 'attic');
  assert.equal(forges.opensOn(list, null), 'codeberg');
  assert.equal(forges.opensOn(list, 'gone'), 'codeberg');
  assert.equal(forges.opensOn([forge({ name: 'attic' }), forge()], null), 'github');
  assert.equal(forges.opensOn([], null), 'github');
});

test('a ledger row reads its base URL, health, poll interval and Consumer count', () => {
  assert.deepEqual(forges.ledgerRow(forge({ consumers: 2 })), {
    name: 'github', base: 'https://github.com', mark: 'ok', word: 'Polling',
    interval: '60 s', warn: false, stretched: false, consumers: 2, idle: false,
  });
  assert.equal(forges.ledgerRow(forge({ health: 'credential_failing' })).word, 'Credential failing');
});

test('an absent or unrecognised health reads Unknown with a neutral mark', () => {
  for (const health of [undefined, 'sulking']) {
    const row = forges.ledgerRow(forge({ health }));
    assert.deepEqual([row.word, row.mark], ['Unknown', 'done']);
  }
});

test('an interval over 5 minutes is warned about, and a stretched one marked', () => {
  assert.equal(forges.ledgerRow(forge({ interval_seconds: 300 })).warn, false);
  const row = forges.ledgerRow(forge({ interval_seconds: 450, stretched: true }));
  assert.deepEqual([row.interval, row.warn, row.stretched], ['7 min 30 s', true, true]);
  assert.equal(forges.ledgerRow(forge({ interval_seconds: 600 })).interval, '10 min');
});

test('a Forge with no Consumers reads No Consumers, greyed, with no interval', () => {
  const row = forges.ledgerRow(forge({ health: 'no_consumers', consumers: 0, interval_seconds: 600, stretched: true }));
  assert.deepEqual(
    [row.word, row.mark, row.idle, row.interval, row.warn, row.stretched],
    ['No Consumers', 'done', true, '—', false, false],
  );
});

/** A connected `<gale-forges>` over an empty store, and its parts by selector. */
function open(attributes = {}) {
  stream?.emit('reset', {});
  const el = new (elements.get('gale-forges'))();
  for (const [n, v] of Object.entries(attributes)) el.setAttribute(n, v);
  el.isConnected = true;
  el.connectedCallback();
  const at = (s) => el.shadowRoot.querySelector(s);
  return { el, at };
}

test('the ledger lists every Forge, counts those needing attention, and cannot add one yet', () => {
  const { el, at } = open();
  stream.emit('forge', forge({ health: 'credential_failing', interval_seconds: 600, stretched: true }));
  stream.emit('forge', forge({ name: 'attic', base_url: 'https://attic.test', health: 'no_consumers', consumers: 0 }));

  const rows = at('tbody').innerHTML;
  assert.match(rows, /data-forge="github"[\s\S]*https:\/\/github\.com[\s\S]*mark attention[\s\S]*Credential failing[\s\S]*class="warn"[\s\S]*10 min[\s\S]*rate-limited/);
  assert.match(rows, /data-forge="attic"[\s\S]*class="idle"[\s\S]*mark done[\s\S]*No Consumers[\s\S]*—/);
  assert.equal(at('.attention').textContent, '1 Forge needs attention.');
  assert.match(el.shadowRoot.innerHTML, /<button type="button" disabled>\+ Add Forge<\/button>/);
  el.disconnectedCallback();
});

const pickRow = (at, name) => at('tbody').listeners.click({ target: { closest: () => ({ dataset: { forge: name } }) } });
const attic = (over) => forge({ name: 'attic', base_url: 'https://attic.test', health: 'credential_failing', ...over });

test('the detail opens on the route’s Forge, else one with a problem, else github', () => {
  const first = open();
  stream.emit('forge', forge());
  assert.equal(first.at('.title').textContent, 'github');
  stream.emit('forge', attic());
  assert.equal(first.at('.title').textContent, 'attic');
  assert.equal(first.at('.github').hidden, true);
  first.el.setAttribute('forge', 'github');
  assert.equal(first.at('.title').textContent, 'github');
  assert.equal(first.at('.github').hidden, false);
  assert.match(first.at('.overview').innerHTML, /https:\/\/github\.com[\s\S]*Polling[\s\S]*Every 60 s/);
  first.el.disconnectedCallback();

  const named = open({ forge: 'github' });
  stream.emit('forge', forge());
  stream.emit('forge', attic());
  assert.equal(named.at('.title').textContent, 'github');
  named.el.disconnectedCallback();
});

test('once the Operator picks a Forge, later snapshots leave it open until the route names another', () => {
  const { el, at } = open();
  stream.emit('forge', forge());
  stream.emit('forge', attic({ health: 'polling' }));
  pickRow(at, 'attic');
  assert.equal(at('.title').textContent, 'attic');
  assert.match(at('tbody').innerHTML, /data-forge="attic" class="selected"[\s\S]*aria-current="true"/);

  stream.emit('forge', forge({ health: 'credential_failing' }));
  assert.equal(at('.title').textContent, 'attic');

  el.setAttribute('forge', 'github');
  assert.equal(at('.title').textContent, 'github');
  el.disconnectedCallback();
});

test('interacting with the detail keeps it open until the route names another', () => {
  for (const event of ['focusin', 'pointerdown']) {
    const { el, at } = open();
    // Before gale has said anything, `github` is only a fallback: not a choice to keep.
    at('.detail').listeners[event]?.();
    stream.emit('forge', attic());
    assert.equal(at('.title').textContent, 'attic');

    stream.emit('forge', forge());
    at('.detail').listeners[event]?.();
    stream.emit('forge', attic({ health: 'polling' }));
    assert.equal(at('.title').textContent, 'attic', event);
    stream.emit('forge', forge({ health: 'credential_failing' }));
    assert.equal(at('.title').textContent, 'attic', event);

    el.setAttribute('forge', 'github');
    assert.equal(at('.title').textContent, 'github');
    el.disconnectedCallback();
  }
});

test('the credential form is filled from the stored credential once, then keeps what was typed', () => {
  const { el, at } = open();
  assert.equal(at('.form').innerHTML, '', 'no form before gale says what is stored');
  stream.emit('forge', forge());
  const form = at('.form').innerHTML;
  assert.match(form, /value="gh auth token"/);
  stream.emit('forge', forge({ credential: { kind: 'app', app_id: 7, status: 'ok' } }));
  assert.equal(at('.form').innerHTML, form);
  el.disconnectedCallback();
});

test('the detail shows only its own Forge’s Consumers, and the shared limit only for a shared token', () => {
  const { el, at } = open();
  stream.emit('consumer', { name: 'api', forge: 'github', repo: 'acme/api' });
  stream.emit('consumer', { name: 'docs', forge: 'attic', repo: 'acme/docs' });
  stream.emit('forge', forge());

  assert.match(at('.overview').innerHTML, /<dt>Consumers<\/dt><dd><a href="#consumer=api">api<\/a><\/dd>/);
  assert.match(at('.forges').innerHTML, /#consumer=api/);
  assert.doesNotMatch(at('.forges').innerHTML, /docs/);
  assert.equal(at('.note').hidden, true);

  stream.emit('forge', forge({ shared_token: true }));
  assert.equal(at('.note').hidden, false);
  assert.match(at('.note').textContent, /share one GitHub rate limit/);
  el.disconnectedCallback();
});

test('a problem raises a banner; with no Consumers a bad credential is not yet one', () => {
  const { el, at } = open();
  const failed = { kind: 'token', from: 'command', command: 'false', status: 'failed', reason: 'GitHub rejected the token (401)' };
  stream.emit('forge', forge({ health: 'credential_failing', consumers: 2, credential: failed }));
  assert.equal(at('.banner').hidden, false);
  assert.equal(
    at('.banner').textContent,
    'Credential failing. GitHub rejected the token (401). Polling and launches have stopped for its 2 Consumers.',
  );
  assert.doesNotMatch(at('.credential').innerHTML, /not a problem until/);
  assert.match(
    forges.bannerText(forge({ health: 'down', poll: { reason: 'GitHub is not answering.' } })),
    /answering\. Polling/,
  );

  for (const credential of [failed, { kind: null, status: 'missing' }]) {
    stream.emit('forge', forge({ health: 'no_consumers', consumers: 0, credential }));
    assert.equal(at('.banner').hidden, true);
    assert.match(at('.credential').innerHTML, /not a problem until a Consumer uses this Forge/);
  }
  stream.emit('forge', forge({ health: 'no_consumers', consumers: 0 }));
  assert.doesNotMatch(at('.credential').innerHTML, /not a problem until/);
  el.disconnectedCallback();
});

await import('../web/components/gale-settings.js');

test('Settings hands the route’s Forge to the tab without rebuilding it', () => {
  const settings = new (elements.get('gale-settings'))();
  settings.setAttribute('tab', 'forges');
  settings.setAttribute('forge', 'github');
  settings.isConnected = true;
  settings.connectedCallback();
  const tab = new (elements.get('gale-forges'))();
  const section = settings.shadowRoot.querySelector('gale-forges');
  Object.assign(section, { setAttribute: (n, v) => tab.setAttribute(n, v), removeAttribute: (n) => tab.removeAttribute(n) });
  assert.match(settings.shadowRoot.innerHTML, /<gale-forges forge="github"><\/gale-forges>/);

  settings.shadowRoot.innerHTML = 'kept';
  settings.setAttribute('forge', 'attic');
  settings.setAttribute('tab', 'forges');
  assert.equal(tab.getAttribute('forge'), 'attic');
  settings.removeAttribute('forge');
  assert.equal(tab.getAttribute('forge'), null);
  assert.equal(settings.shadowRoot.innerHTML, 'kept');
});

const panel = await import('../web/components/gale-panel.js');

test('the panel passes the route’s Forge to the Settings element, kept across routes', () => {
  const made = [];
  const element = () => {
    const attributes = {};
    return {
      attributes,
      setAttribute: (n, v) => { attributes[n] = v; },
      removeAttribute: (n) => { delete attributes[n]; },
    };
  };
  globalThis.document = { createElement: () => made[made.push(element()) - 1] };
  const { PANELS } = panel;

  PANELS.settings({ name: 'settings', tab: 'forges', forge: 'github' });
  assert.deepEqual(made[0].attributes, { forge: 'github', tab: 'forges' });

  globalThis.location = { hash: '#settings=forges&forge=attic' };
  const host = new (elements.get('gale-panel'))();
  const current = element();
  host.shadowRoot.querySelector = () => current;
  host.render();
  assert.deepEqual(current.attributes, { forge: 'attic', tab: 'forges' });
  location.hash = '#settings=secrets';
  host.render();
  assert.deepEqual(current.attributes, { tab: 'secrets' });
});
