import { GaleElement, sheet } from './base.js';
import { store } from '../store.js';
import { actionLine, removeStep, remove, activity } from '../consumers.js';

const esc = (s) => String(s ?? '').replace(/[&<>"']/g, (c) => `&#${c.charCodeAt(0)};`);

/**
 * The `#consumer=<name>` panel (R-WEB-4). So far: the conditions, the
 * Clone, the Action timeline and a two-step Remove. Pause / Resume, Retry
 * prepare, the facts, Settings, Secrets and GitHub come with their tickets.
 * Attribute `name`: the Consumer.
 */
class GaleConsumerDetail extends GaleElement {
  static styles = sheet(`
    :host { display: block; }
    h2 { font: 700 24px/1.15 var(--display); letter-spacing: -.03em; margin: 0; }
    h3 { font-size: 12px; text-transform: uppercase; letter-spacing: .06em; color: var(--muted); margin: 26px 0 8px; }
    ul { list-style: none; margin: 0; padding: 0; display: grid; gap: 6px; }
    .cond { color: var(--cond-quiet); }
    .cond.add_failed { color: var(--attention); }
    .at { color: var(--muted); font-size: 12px; display: block; }
    .remove { margin-top: 30px; display: flex; gap: 8px; align-items: center; flex-wrap: wrap; }
    .remove p { margin: 0; flex-basis: 100%; }
    .danger { border-color: var(--attention); color: var(--attention); }
    .error { color: var(--attention); }
  `);

  static observedAttributes = ['name'];

  #actions = null;
  #step = 'idle';
  #error = '';

  get name() {
    return this.getAttribute('name') ?? '';
  }

  attributeChangedCallback() {
    if (!this.isConnected) return;
    this.#actions = null;
    this.#step = 'idle';
    this.render();
    this.#loadActivity();
  }

  subscribe() {
    this.listen('consumer', (c) => {
      if (c.name !== this.name) return;
      this.render();
      this.#loadActivity();
    });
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
      ? `<p class="muted">Cloned on ${esc(clone.host)}: ${esc(clone.default_branch)} at <code>${esc((clone.tip ?? '').slice(0, 12))}</code>.</p>`
      : '';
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
    this.shadowRoot.innerHTML = `
      <h2>${esc(c.name)}</h2>
      <p class="muted">${esc(c.repo)}</p>
      ${c.conditions?.length ? `<ul>${c.conditions.map((k) => `<li class="cond ${esc(k.code)}">${esc(k.sentence)}</li>`).join('')}</ul>` : ''}
      ${facts}
      <h3>Activity</h3>
      ${timeline}
      <div class="remove">${removal}</div>
      ${this.#error ? `<p class="error" role="alert">${esc(this.#error)}</p>` : ''}`;
    for (const b of this.shadowRoot.querySelectorAll('[data-act]')) {
      b.addEventListener('click', () => this.#onRemove(b.dataset.act));
    }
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
