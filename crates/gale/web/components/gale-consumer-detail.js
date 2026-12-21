import { GaleElement, sheet } from './base.js';
import { store } from '../store.js';
import {
  actionLine, removeStep, remove, activity, prepareFacts, canRetryPrepare, retryPrepare,
  setPaused, setCap, parseCap,
} from '../consumers.js';
import { forgeCredential, scopeKey } from '../secrets.js';
import { appForge } from '../credential.js';
import './gale-secrets-settings.js';

const esc = (s) => String(s ?? '').replace(/[&<>"']/g, (c) => `&#${c.charCodeAt(0)};`);

/**
 * The `#consumer=<name>` panel (R-WEB-4). So far: the conditions, Pause /
 * Resume, Retry prepare (only when the tip failed Prepare), the facts
 * (Prepared revision, tip, spindrift release, Footprint), the Clone,
 * Settings (Most Runs at once), its Secrets (each name it uses: Edit for
 * its own, Override for inherited ones), GitHub (its Forge credential), the
 * Action timeline and a two-step Remove.
 * Attribute `name`: the Consumer.
 */
class GaleConsumerDetail extends GaleElement {
  static styles = sheet(`
    :host { display: block; }
    h2 { font: 700 24px/1.15 var(--display); letter-spacing: -.03em; margin: 0; }
    h3 { font-size: 12px; text-transform: uppercase; letter-spacing: .06em; color: var(--muted); margin: 26px 0 8px; }
    ul { list-style: none; margin: 0; padding: 0; display: grid; gap: 6px; }
    .cond { color: var(--cond-quiet); }
    .cond.add_failed, .cond.tip_failed, .cond.secrets_unavailable, .cond.unreachable, .cond.unhealthy { color: var(--attention); }
    .cond.untested_spindrift { color: var(--attention); }
    dl { display: grid; grid-template-columns: max-content 1fr; gap: 6px 16px; margin: 16px 0 0; }
    dt { color: var(--muted); }
    dd { margin: 0; }
    .warn { color: var(--attention); margin-left: 6px; }
    .retry { margin-top: 12px; }
    .at { color: var(--muted); font-size: 12px; display: block; }
    .remove { margin-top: 30px; display: flex; gap: 8px; align-items: center; flex-wrap: wrap; }
    .remove p { margin: 0; flex-basis: 100%; }
    .danger { border-color: var(--attention); color: var(--attention); }
    .error { color: var(--attention); }
    .controls { margin-top: 12px; display: flex; gap: 8px; flex-wrap: wrap; }
    form { display: flex; gap: 8px; align-items: end; flex-wrap: wrap; }
    label { display: grid; gap: 4px; color: var(--muted); }
    input { font: inherit; color: var(--ink); background: var(--surface); border: 1px solid var(--line); border-radius: 8px; padding: 6px 10px; width: 8em; }
  `);

  static observedAttributes = ['name'];

  #actions = null;
  #step = 'idle';
  #error = '';
  #retrying = false;
  #pausing = false;
  /** What the Operator has typed in Most Runs at once, until saved. */
  #capText = null;

  get name() {
    return this.getAttribute('name') ?? '';
  }

  attributeChangedCallback() {
    if (!this.isConnected) return;
    this.#actions = null;
    this.#step = 'idle';
    this.#capText = null;
    this.render();
    this.#loadActivity();
  }

  subscribe() {
    this.listen('consumer', (c) => {
      if (c.name !== this.name) return;
      this.render();
      this.#loadActivity();
    });
    this.listen('secrets', () => this.#renderForge());
    this.listen('status', () => this.#renderForge());
    this.#loadActivity();
  }

  async #loadActivity() {
    const name = this.name;
    try {
      const actions = await activity(name);
      if (name !== this.name) return;
      this.#actions = actions;
    } catch (err) {
      this.#actions = [];
      this.#error = err.message;
    }
    this.render();
  }

  render() {
    const c = store.get('consumer', this.name);
    if (!c) {
      this.shadowRoot.innerHTML = `<h2>${esc(this.name)}</h2><p class="muted">There is no Consumer by that name.</p>`;
      return;
    }
    const clone = c.clone ?? {};
    const facts = clone.state === 'cloned'
      ? `<dl>${prepareFacts(c).map((f) => `<dt>${esc(f.label)}</dt><dd><code>${esc(f.value)}</code>${f.warning ? `<span class="warn">${esc(f.warning)}</span>` : ''}</dd>`).join('')}</dl>
         <p class="muted">Cloned on ${esc(clone.host)}: ${esc(clone.default_branch)}.</p>`
      : '';
    const retry = canRetryPrepare(c)
      ? `<button type="button" class="retry" data-retry ${this.#retrying ? 'disabled' : ''}>Retry prepare</button>`
      : '';
    // Resume also clears Unhealthy (R-RUN-5).
    const stopped = c.paused || c.unhealthy;
    const pause = `<button type="button" data-pause ${this.#pausing ? 'disabled' : ''}>${stopped ? 'Resume' : 'Pause'}</button>`;
    const saved = c.cap == null ? '' : String(c.cap);
    const typed = this.#capText ?? saved;
    const timeline = this.#actions === null
      ? '<p class="muted">Loading…</p>'
      : this.#actions.length
        ? `<ul>${this.#actions.map((a) => `<li><span class="at">${esc(a.at)}</span>${esc(actionLine(a))}</li>`).join('')}</ul>`
        : '<p class="muted">Nothing yet.</p>';
    let removal;
    switch (this.#step) {
      case 'confirm':
      case 'removing':
        removal = `<p>Remove ${esc(c.name)}? gale deletes its Clone and Secrets. Its history stays.</p>
          <button type="button" class="danger" data-act="click" ${this.#step === 'removing' ? 'disabled' : ''}>Remove ${esc(c.name)}</button>
          <button type="button" data-act="cancel">Keep it</button>`;
        break;
      default:
        removal = '<button type="button" class="danger" data-act="click">Remove</button>';
    }
    // The Secrets section keeps its element (and any open form) across
    // renders; only the parts around it are redrawn.
    if (!this.shadowRoot.querySelector('.top')) {
      this.shadowRoot.innerHTML = `
        <div class="top"></div>
        <h3>Secrets</h3>
        <gale-secrets-settings></gale-secrets-settings>
        <h3>GitHub</h3>
        <p class="forge"></p>
        <div class="bottom"></div>`;
    }
    const own = this.shadowRoot.querySelector('gale-secrets-settings');
    if (own.getAttribute('consumer') !== c.name) own.setAttribute('consumer', c.name);
    this.shadowRoot.querySelector('.top').innerHTML = `
      <h2>${esc(c.name)}</h2>
      <p class="muted">${esc(c.repo)}</p>
      ${c.conditions?.length ? `<ul>${c.conditions.map((k) => `<li class="cond ${esc(k.code)}">${esc(k.sentence)}</li>`).join('')}</ul>` : ''}
      <div class="controls">${pause}${retry}</div>
      ${facts}
      <h3>Settings</h3>
      <form data-cap>
        <label>Most Runs at once<input name="cap" inputmode="numeric" placeholder="No limit" value="${esc(typed)}"></label>
        <button type="submit" ${typed.trim() === saved ? 'disabled' : ''}>Save changes</button>
      </form>`;
    this.#renderForge();
    this.shadowRoot.querySelector('.bottom').innerHTML = `
      <h3>Activity</h3>
      ${timeline}
      <div class="remove">${removal}</div>
      ${this.#error ? `<p class="error" role="alert">${esc(this.#error)}</p>` : ''}`;
    for (const b of this.shadowRoot.querySelectorAll('[data-act]')) {
      b.addEventListener('click', () => this.#onRemove(b.dataset.act));
    }
    this.shadowRoot.querySelector('[data-retry]')?.addEventListener('click', () => this.#onRetry());
    this.shadowRoot.querySelector('[data-pause]').addEventListener('click', () => this.#onPause(!stopped));
    const form = this.shadowRoot.querySelector('[data-cap]');
    const input = form.querySelector('input');
    input.addEventListener('input', () => {
      this.#capText = input.value;
      form.querySelector('button').disabled = input.value.trim() === saved;
    });
    form.addEventListener('submit', (e) => {
      e.preventDefault();
      this.#onCap(input.value);
    });
  }

  async #onPause(paused) {
    this.#pausing = true;
    this.#error = '';
    this.render();
    try {
      await setPaused(this.name, paused);
    } catch (err) {
      this.#error = err.message;
    }
    this.#pausing = false;
    this.render();
  }

  async #onCap(text) {
    const { cap, error } = parseCap(text);
    this.#error = error ?? '';
    if (error) {
      this.render();
      return;
    }
    try {
      await setCap(this.name, cap);
      this.#capText = null;
    } catch (err) {
      this.#error = err.message;
    }
    this.render();
  }

  /** The GitHub section: its Forge credential (R-WEB-4, R-SEC-6). */
  #renderForge() {
    const slot = this.shadowRoot.querySelector('.forge');
    if (!slot) return;
    const own = store.get('secrets', scopeKey(this.name))?.entries ?? [];
    const gale = store.get('secrets', 'gale')?.entries ?? [];
    const app = appForge(store.get('status')?.credential, store.get('consumer', this.name)?.repo);
    slot.textContent = `Forge credential: ${forgeCredential(own, gale, app).text}`;
  }

  async #onRetry() {
    this.#retrying = true;
    this.#error = '';
    this.render();
    try {
      await retryPrepare(this.name);
    } catch (err) {
      this.#error = err.message;
    }
    this.#retrying = false;
    this.render();
  }

  async #onRemove(event) {
    this.#step = removeStep(this.#step, event);
    this.#error = '';
    this.render();
    if (this.#step !== 'removing') return;
    try {
      await remove(this.name);
      history.pushState(null, '', location.pathname + location.search);
      window.dispatchEvent(new HashChangeEvent('hashchange'));
    } catch (err) {
      this.#step = removeStep(this.#step, 'failed');
      this.#error = err.message;
      this.render();
    }
  }
}

customElements.define('gale-consumer-detail', GaleConsumerDetail);
