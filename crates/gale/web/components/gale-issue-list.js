import { GaleElement, sheet } from './base.js';
import { store } from '../store.js';
import { firstCondition, runsLine, setPaused } from '../consumers.js';
import { age, filters, groupOf, rowLine, visible } from '../queue.js';
import { CONTROL_LABELS, control, controlsFor } from '../runs.js';

import { esc } from '../html.js';

/** The dot class for a group. */
const MARK = { attention: 'attention', live: 'live', queued: 'queued', waiting: 'waiting', done: 'done' };

/**
 * The issue list (R-WEB-1, R-WEB-2, R-WEB-3), grouped under Consumer
 * headers: the name in display type, the repo, live Runs against the cap,
 * the Footprint, the first condition as a sentence, and Pause / Resume. Under each, the issues the state and text filters keep: the
 * number and title, then the status and its reason in words, with the
 * Kind, age and only the controls the status allows on the right
 * (R-RUN-6: Run next, Stop, Cancel, Force kill). A Consumer with no matching issues stays
 * visible. A header opens `#consumer=<name>`, a row `#issue=<name>/<n>`.
 */
class GaleIssueList extends GaleElement {
  static styles = sheet(`
    :host { display: block; padding: 8px 40px 40px; }
    :host([hidden]) { display: none; }
    section { border-bottom: 1px solid var(--line); position: relative; }
    .tools { position: absolute; top: 16px; right: 0; display: flex; gap: 12px; align-items: baseline; color: var(--muted); }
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
    .side { grid-row: 1 / span 2; grid-column: 3; color: var(--muted); display: flex; gap: 12px; align-items: baseline; }
    .side button { padding: 2px 8px; }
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
    // A live row's controls follow its Run (Force kill after the timeout).
    this.listen('run', (run) => {
      if (run.live || this.shadowRoot.querySelector(`[data-run="${CSS.escape(run.id)}"]`)) this.render();
    });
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
        const queue = store.get('queue', c.name);
        const footprint = c.prepared ? ` · ${Math.round((c.prepared.footprint_bytes / 1024 ** 3) * 10) / 10} GiB each` : '';
        return `<section>
          <div class="tools">
            <span>${esc(runsLine(c, queue))}${esc(footprint)}</span>
            <button type="button" data-pause="${esc(c.name)}" data-paused="${c.paused || c.unhealthy ? '1' : ''}">${c.paused || c.unhealthy ? 'Resume' : 'Pause'}</button>
          </div>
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
    for (const b of this.shadowRoot.querySelectorAll('[data-control]')) {
      b.addEventListener('click', async (e) => {
        e.preventDefault();
        e.stopPropagation();
        b.disabled = true;
        try {
          await control(b.dataset.control, {
            consumer: b.dataset.consumer,
            issue: Number(b.dataset.issue),
            run: b.dataset.run,
            kind: b.dataset.kind,
          });
        } catch (err) {
          b.disabled = false;
          b.title = err.message;
        }
      });
    }
    for (const b of this.shadowRoot.querySelectorAll('[data-pause]')) {
      b.addEventListener('click', async () => {
        b.disabled = true;
        try {
          await setPaused(b.dataset.pause, !b.dataset.paused);
        } catch (err) {
          b.disabled = false;
          b.title = err.message;
        }
      });
    }
  }

  row(consumer, item) {
    const href = `#issue=${encodeURIComponent(consumer.name)}/${item.number}`;
    const run = item.run ? store.get('run', item.run) : null;
    const buttons = controlsFor(item, run, run)
      .filter((c) => c !== 'retry')
      .map((c) => `<button type="button" data-control="${c}" data-consumer="${esc(consumer.name)}" data-issue="${item.number}" data-kind="${esc(item.kind)}"${item.run ? ` data-run="${esc(item.run)}"` : ''}>${CONTROL_LABELS[c]}</button>`)
      .join('');
    return `<li><a href="${href}">
      <span class="mark ${MARK[groupOf(item.status)]}"></span>
      <span class="title"><span class="num">#${item.number}</span>${esc(item.title)}</span>
      <span class="side">${buttons}<span>${esc(item.kind)}</span><time datetime="${esc(item.updated_at)}">${age(item.updated_at)}</time></span>
      <span class="why">${esc(rowLine(item))}</span>
    </a></li>`;
  }
}

customElements.define('gale-issue-list', GaleIssueList);
