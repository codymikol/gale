import { GaleElement, sheet } from './base.js';
import { store } from '../store.js';
import { firstCondition } from '../consumers.js';

const esc = (s) => String(s ?? '').replace(/[&<>"']/g, (c) => `&#${c.charCodeAt(0)};`);

/**
 * The issue list (R-WEB-1, R-WEB-2, R-WEB-3), grouped under Consumer
 * headers. So far it shows the headers: the name in display type, the repo
 * and the first condition as a sentence. A Consumer with no issues stays
 * visible. Clicking a header opens `#consumer=<name>`.
 */
class GaleIssueList extends GaleElement {
  static styles = sheet(`
    :host { display: block; padding: 8px 40px 40px; }
    :host([hidden]) { display: none; }
    section { border-bottom: 1px solid var(--line); }
    .head {
      display: grid; grid-template-columns: auto 1fr; gap: 2px 14px; align-items: baseline;
      width: 100%; text-align: left; border: none; border-radius: 0; background: none; padding: 18px 0 14px;
    }
    .head:hover .name { text-decoration: underline; }
    .name { font: 700 20px/1.1 var(--display); letter-spacing: -.03em; }
    .repo { color: var(--muted); }
    .cond { grid-column: 1 / -1; color: var(--cond-quiet); }
    .cond.attention { color: var(--attention); }
  `);

  subscribe() {
    this.listen('consumer', () => this.render());
    this.listen('reset', () => this.render());
  }

  render() {
    const consumers = store.all('consumer').sort((a, b) => a.name.localeCompare(b.name));
    this.hidden = consumers.length === 0;
    this.shadowRoot.innerHTML = consumers
      .map((c) => {
        const cond = firstCondition(c);
        return `<section>
          <button type="button" class="head" data-name="${esc(c.name)}">
            <span class="name">${esc(c.name)}</span>
            <span class="repo">${esc(c.repo)}</span>
            ${cond ? `<span class="cond${cond.attention ? ' attention' : ''}">${esc(cond.sentence)}</span>` : ''}
          </button>
        </section>`;
      })
      .join('');
    for (const b of this.shadowRoot.querySelectorAll('[data-name]')) {
      b.addEventListener('click', () => { location.hash = `consumer=${encodeURIComponent(b.dataset.name)}`; });
    }
  }
}

customElements.define('gale-issue-list', GaleIssueList);
