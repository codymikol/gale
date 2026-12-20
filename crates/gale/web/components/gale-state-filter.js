import { GaleElement, sheet } from './base.js';
import { store } from '../store.js';
import { GROUPS, counts, filters } from '../queue.js';

/**
 * The state filter (R-WEB-1): one choice of All, Needs attention, Live,
 * Queued, Waiting or Done, each with the count the text filter leaves.
 */
class GaleStateFilter extends GaleElement {
  static styles = sheet(`
    :host { display: block; padding: 14px 40px 0; }
    :host([hidden]) { display: none; }
    [role=radiogroup] { display: flex; gap: 6px; flex-wrap: wrap; }
    button { display: inline-flex; gap: 8px; align-items: center; border-radius: 999px; padding: 4px 12px; }
    button[aria-checked=true] { background: var(--sel); border-color: var(--ink); }
    .n { color: var(--muted); }
  `);

  connectedCallback() {
    this.onFilters = () => this.render();
    filters.addEventListener('change', this.onFilters);
    super.connectedCallback();
  }

  disconnectedCallback() {
    filters.removeEventListener('change', this.onFilters);
    super.disconnectedCallback();
  }

  subscribe() {
    this.listen('queue', () => this.render());
    this.listen('consumer', () => this.render());
    this.listen('reset', () => this.render());
  }

  render() {
    const consumers = store.all('consumer');
    this.hidden = consumers.length === 0;
    const queues = new Map(store.all('queue').map((q) => [q.consumer, q]));
    const n = counts(consumers, queues, filters.text);
    const mark = { attention: 'attention', live: 'live', queued: 'queued', waiting: 'waiting', done: 'done' };
    this.shadowRoot.innerHTML = `<div role="radiogroup" aria-label="Show">${GROUPS.map(
      ([id, label]) => `<button type="button" role="radio" data-group="${id}" aria-checked="${filters.group === id}">
        ${mark[id] ? `<span class="mark ${mark[id]}"></span>` : ''}${label} <span class="n">${n[id]}</span>
      </button>`,
    ).join('')}</div>`;
    for (const b of this.shadowRoot.querySelectorAll('[data-group]')) {
      b.addEventListener('click', () => filters.set({ group: b.dataset.group }));
    }
  }
}

customElements.define('gale-state-filter', GaleStateFilter);
