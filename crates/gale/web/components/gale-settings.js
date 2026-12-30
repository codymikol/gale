import { GaleElement, sheet } from './base.js';
import { FIELDS, toInputs, fromInputs, isChanged } from '../settings-form.js';
import { gib } from '../capacity.js';
import { SETTINGS_TABS } from '../routes.js';

import { esc } from '../html.js';

/**
 * Settings (R-WEB-5): one panel of tabbed forms, at `#settings=<tab>`. The
 * tabs, their order and labels are `SETTINGS_TABS` in routes.js (which also
 * maps an unknown tab to the first); each tab is its own element, named
 * here. Tickets add theirs to `TAB_ELEMENTS`; tabs not built yet say so.
 */
export const TAB_ELEMENTS = {
  forges: 'gale-forges',
  secrets: 'gale-secrets-settings',
  capacity: 'gale-settings-capacity',
  history: 'gale-settings-history',
  browser: 'gale-browser-settings',
};

const formStyles = sheet(`
  :host { display: block; }
  form { display: grid; gap: 18px; }
  label { display: grid; gap: 4px; font-weight: 500; }
  .row { display: flex; gap: 8px; align-items: center; }
  input {
    font: inherit; color: var(--ink); background: var(--surface); width: 9em;
    border: 1px solid var(--line); border-radius: 8px; padding: 6px 10px;
  }
  input:focus-visible { outline: 2px solid var(--live); outline-offset: 1px; }
  .unit, .hint { color: var(--muted); font-weight: 400; }
  .hint { font-size: 13px; }
  .err { color: var(--attention); margin: 0; }
  .saved { color: var(--muted); }
  button[disabled] { opacity: .45; cursor: default; }
`);

/**
 * One Settings tab: a form over some of the gale-wide settings, with Save
 * changes disabled until something changes. It PUTs the whole settings
 * document with its fields applied (G-3).
 */
class SettingsForm extends GaleElement {
  static styles = formStyles;
  /** The FIELDS this tab edits. */
  static fields = [];

  #settings = null;
  #status = null;
  #note = '';
  #error = '';

  connectedCallback() {
    super.connectedCallback();
    this.#load();
  }

  subscribe() {
    this.listen('status', (status) => {
      this.#status = status;
      this.#hints();
    });
  }

  async #load() {
    try {
      const res = await fetch('/api/settings');
      if (!res.ok) throw new Error((await res.json()).error?.message ?? res.statusText);
      this.#settings = await res.json();
    } catch (e) {
      this.#error = `gale could not load the settings: ${e.message}`;
    }
    this.render();
  }

  /** The hint under a field, which may depend on `status`. */
  hint(name) {
    return FIELDS[name].hint ?? '';
  }

  get local() {
    return this.#status?.hosts?.find((h) => h.name === 'local') ?? null;
  }

  render() {
    const names = this.constructor.fields;
    if (!this.#settings) {
      this.shadowRoot.innerHTML = this.#error ? `<p class="err">${esc(this.#error)}</p>` : '';
      return;
    }
    const values = toInputs(this.#settings, names);
    this.shadowRoot.innerHTML = `<form novalidate>
      ${names.map((n) => {
        const f = FIELDS[n];
        return `<label>${esc(f.label)}
          <span class="row"><input name="${n}" type="number" inputmode="decimal" step="${f.step}" min="${f.min}"
            value="${esc(values[n])}"><span class="unit">${esc(f.unit)}</span></span>
          <span class="hint" data-hint="${n}">${esc(this.hint(n))}</span></label>`;
      }).join('')}
      <p class="err" role="alert"${this.#error ? '' : ' hidden'}>${esc(this.#error)}</p>
      <div class="row"><button class="primary" type="submit" disabled>Save changes</button>
        <span class="saved" role="status">${esc(this.#note)}</span></div>
    </form>`;
    const form = this.shadowRoot.querySelector('form');
    const save = form.querySelector('button');
    const typed = () => Object.fromEntries(names.map((n) => [n, form.elements[n].value]));
    form.addEventListener('input', () => {
      save.disabled = !isChanged(this.#settings, typed());
      this.shadowRoot.querySelector('.saved').textContent = '';
    });
    form.addEventListener('submit', (e) => {
      e.preventDefault();
      this.#save(typed());
    });
    this.#hints();
  }

  #hints() {
    for (const el of this.shadowRoot.querySelectorAll?.('[data-hint]') ?? []) {
      el.textContent = this.hint(el.dataset.hint);
    }
    const capacity = this.shadowRoot.querySelector?.('input[name="capacity"]');
    if (capacity) capacity.placeholder = this.local?.measured_bytes != null ? gib(this.local.measured_bytes) : '';
  }

  async #save(values) {
    const { settings, error } = fromInputs(this.#settings, values);
    this.#note = '';
    this.#error = error ?? '';
    if (!error) {
      try {
        const res = await fetch('/api/settings', {
          method: 'PUT',
          headers: { 'content-type': 'application/json' },
          body: JSON.stringify(settings),
        });
        const body = await res.json();
        if (!res.ok) throw new Error(body.error?.message ?? res.statusText);
        this.#settings = body;
        this.#note = 'Saved.';
      } catch (e) {
        this.#error = e.message;
      }
    }
    this.render();
    if (this.#error) {
      // Keep what the Operator typed so they can fix it.
      const form = this.shadowRoot.querySelector('form');
      for (const [n, v] of Object.entries(values)) form.elements[n].value = v;
      form.querySelector('button').disabled = false;
    }
  }
}

class GaleSettingsCapacity extends SettingsForm {
  static fields = ['capacity', 'overhead', 'prepare', 'hold'];

  hint(name) {
    if (name !== 'capacity') return super.hint(name);
    const host = this.local;
    if (host?.measured_bytes == null) {
      return 'gale found no container runtime to measure, so set a figure for Runs to launch.';
    }
    return `Leave it empty to use what ${host.runtime.replace('_', ' ')} reports minus 512 MiB: ${gib(host.measured_bytes)} GiB.`;
  }
}

class GaleSettingsHistory extends SettingsForm {
  static fields = ['retention'];
}

customElements.define('gale-settings-capacity', GaleSettingsCapacity);
customElements.define('gale-settings-history', GaleSettingsHistory);

/** `<gale-settings tab="secrets">`: the tab strip and the chosen tab. */
class GaleSettings extends GaleElement {
  static styles = sheet(`
    :host { display: block; }
    h2 { font: 700 22px/1.1 var(--display); letter-spacing: -.03em; margin: 0 0 14px; }
    nav { display: flex; gap: 4px; border-bottom: 1px solid var(--line); margin-bottom: 20px; }
    nav a {
      color: var(--muted); text-decoration: none; padding: 6px 10px;
      border-bottom: 2px solid transparent; margin-bottom: -1px;
    }
    nav a[aria-current="page"] { color: var(--ink); border-bottom-color: var(--ink); }
    nav a:focus-visible { outline: 2px solid var(--live); outline-offset: 2px; }
    .muted { color: var(--muted); }
  `);

  static observedAttributes = ['tab', 'forge'];

  attributeChangedCallback(name, old, value) {
    if (!this.isConnected) return;
    if (name === 'tab') {
      // A rebuild would lose what the Operator typed into the tab.
      if (old !== value) this.render();
      return;
    }
    const forges = this.shadowRoot.querySelector('gale-forges');
    if (value === null) forges?.removeAttribute('forge');
    else forges?.setAttribute('forge', value);
  }

  render() {
    const want = this.getAttribute('tab');
    const [tab] = SETTINGS_TABS.find(([id]) => id === want) ?? SETTINGS_TABS[0];
    const element = TAB_ELEMENTS[tab];
    const forge = this.getAttribute('forge');
    const attrs = element === 'gale-forges' && forge ? ` forge="${esc(forge)}"` : '';
    this.shadowRoot.innerHTML = `<h2>Settings</h2>
      <nav aria-label="Settings tabs">${SETTINGS_TABS.map(([id, label]) =>
        `<a href="#settings=${id}"${id === tab ? ' aria-current="page"' : ''}>${label}</a>`).join('')}</nav>
      <section>${element ? `<${element}${attrs}></${element}>` : '<p class="muted">Not available yet.</p>'}</section>`;
  }
}

customElements.define('gale-settings', GaleSettings);
