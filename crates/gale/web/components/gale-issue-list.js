import { GaleElement, sheet } from './base.js';
import { store } from '../store.js';
import { firstCondition } from '../consumers.js';
import { age, filters, groupOf, rowLine, visible } from '../queue.js';

const esc = (s) => String(s ?? '').replace(/[&<>"']/g, (c) => `&#${c.charCodeAt(0)};`);

/** The dot class for a group. */
const MARK = { attention: 'attention', live: 'live', queued: 'queued', waiting: 'waiting', done: 'done' };

/**
 * The issue list (R-WEB-1, R-WEB-2, R-WEB-3), grouped under Consumer
 * headers: the name in display type, the repo and the first condition as
 * a sentence. Under each, the issues the state and text filters keep: the
 * number and title, then the status and its reason in words, with the
 * Kind and age on the right. A Consumer with no matching issues stays
 * visible. A header opens `#consumer=<name>`, a row `#issue=<name>/<n>`.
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
    ul { list-style: none; margin: 0 0 12px; padding: 0; }
    li a {
      display: grid; grid-template-columns: 16px 1fr auto; gap: 0 10px; align-items: baseline;
      padding: 8px 6px; border-radius: 6px; color: inherit; text-decoration: none;
    }
    li a:hover { background: var(--sel); }
    .mark { align-self: center; }
    .title { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
    .num { color: var(--muted); margin-right: 6px; }
    .why { grid-column: 2; color: var(--muted); }
    .side { grid-row: 1 / span 2; grid-column: 3; color: var(--muted); display: flex; gap: 12px; }
    .empty { color: var(--muted); margin: 0 0 14px; }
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
    this.listen('consumer', () => this.render());
    this.listen('queue', () => this.render());
    this.listen('reset', () => this.render());
  }

  render() {
    const consumers = store.all('consumer').sort((a, b) => a.name.localeCompare(b.name));
    this.hidden = consumers.length === 0;
    const filtering = filters.group !== 'all' || filters.text.trim() !== '';
    this.shadowRoot.innerHTML = consumers
      .map((c) => {
        const cond = firstCondition(c);
        const rows = visible(c, store.get('queue', c.name), filters.group, filters.text);
        const list = rows.length
          ? `<ul>${rows.map((i) => this.row(c, i)).join('')}</ul>`
          : `<p class="empty">${filtering ? 'No issues match.' : 'Nothing in its Queue.'}</p>`;
        return `<section>
          <button type="button" class="head" data-name="${esc(c.name)}">
            <span class="name">${esc(c.name)}</span>
            <span class="repo">${esc(c.repo)}</span>
            ${cond ? `<span class="cond${cond.attention ? ' attention' : ''}">${esc(cond.sentence)}</span>` : ''}
          </button>
          ${list}
        </section>`;
      })
      .join('');
    for (const b of this.shadowRoot.querySelectorAll('[data-name]')) {
      b.addEventListener('click', () => { location.hash = `consumer=${encodeURIComponent(b.dataset.name)}`; });
    }
  }

  row(consumer, item) {
    const href = `#issue=${encodeURIComponent(consumer.name)}/${item.number}`;
    return `<li><a href="${href}">
      <span class="mark ${MARK[groupOf(item.status)]}"></span>
      <span class="title"><span class="num">#${item.number}</span>${esc(item.title)}</span>
      <span class="side"><span>${esc(item.kind)}</span><time datetime="${esc(item.updated_at)}">${age(item.updated_at)}</time></span>
      <span class="why">${esc(rowLine(item))}</span>
    </a></li>`;
  }
}

customElements.define('gale-issue-list', GaleIssueList);
