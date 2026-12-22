import { GaleElement, sheet } from './base.js';
import { store } from '../store.js';
import { actionLine, issueUrl, repoUrl } from '../consumers.js';
import { markOf, statusWord } from '../queue.js';
import { CONTROL_LABELS, control, controlsFor, issueActivity, issueRuns, pickRun, runFacts } from '../runs.js';

import { esc } from '../html.js';

/**
 * The `#issue=<consumer>/<n>[&run=<id>]` panel (R-WEB-4): the title and
 * status, the shown Run's facts (the route's Run, else the latest), the
 * earlier Runs, the Action timeline and the live log. When a new Run of
 * the issue starts, the panel follows it. It shows the Run
 * controls its status allows (R-RUN-6). The issue number links to the
 * GitHub issue and the Consumer name to its GitHub repo.
 * Attributes: `consumer`, `issue`, and `run` when the route names one.
 */
class GaleIssueDetail extends GaleElement {
  static styles = sheet(`
    :host { display: block; }
    h2 { font: 700 22px/1.2 var(--display); letter-spacing: -.03em; margin: 0; }
    .num { color: var(--muted); margin-right: 6px; text-decoration: none; }
    a.num:hover { text-decoration: underline; }
    .status { display: flex; gap: 8px; align-items: baseline; margin: 8px 0 0; }
    .mark { align-self: center; }
    h3 { font-size: 12px; text-transform: uppercase; letter-spacing: .06em; color: var(--muted); margin: 26px 0 8px; }
    dl { display: grid; grid-template-columns: max-content 1fr; gap: 6px 16px; margin: 0; }
    dt { color: var(--muted); }
    dd { margin: 0; overflow-wrap: anywhere; }
    ul { list-style: none; margin: 0; padding: 0; display: grid; gap: 6px; }
    .at { color: var(--muted); font-size: 12px; display: block; }
    a { color: inherit; }
    .error { color: var(--attention); }
    .controls { display: flex; gap: 8px; margin: 14px 0 0; }
  `);

  static observedAttributes = ['consumer', 'issue', 'run'];

  #runs = null;
  #actions = null;
  #error = '';
  /** The Run the route pinned; dropped when a new Run starts. */
  #pinned = null;
  #log = null;
  /** The repo the header was last rendered with. */
  #repo;

  get consumer() {
    return this.getAttribute('consumer') ?? '';
  }

  get issue() {
    return Number(this.getAttribute('issue'));
  }

  attributeChangedCallback() {
    if (!this.isConnected) return;
    this.#pinned = this.getAttribute('run');
    this.#runs = null;
    this.#actions = null;
    this.render();
    this.#load();
  }

  connectedCallback() {
    this.#pinned = this.getAttribute('run');
    this.#log = document.createElement('gale-log');
    super.connectedCallback();
    this.#load();
  }

  subscribe() {
    this.listen('consumer', (c) => {
      // A rebuild drops keyboard focus from the header's links.
      if (c.name === this.consumer && store.get('consumer', c.name)?.repo !== this.#repo) this.render();
    });
    this.listen('run', (run) => this.#onRun(run));
    this.listen('queue', (q) => {
      if (q.consumer === this.consumer) this.render();
    });
  }

  async #load() {
    const [consumer, issue] = [this.consumer, this.issue];
    try {
      const [runs, actions] = await Promise.all([
        issueRuns(consumer, issue),
        issueActivity(consumer, issue),
      ]);
      if (consumer !== this.consumer || issue !== this.issue) return;
      this.#runs = runs;
      this.#actions = actions;
    } catch (err) {
      this.#runs ??= [];
      this.#actions ??= [];
      this.#error = err.message;
    }
    this.render();
  }

  #onRun(run) {
    if (run.consumer !== this.consumer || run.issue !== this.issue || this.#runs === null) return;
    const known = this.#runs.findIndex((r) => r.id === run.id);
    if (known >= 0) {
      this.#runs[known] = run;
    } else {
      // A new Run of this issue: follow it.
      this.#runs = [run, ...this.#runs].sort((a, b) => (a.id < b.id ? 1 : -1));
      if (this.#pinned) {
        this.#pinned = null;
        history.replaceState(null, '', `#issue=${encodeURIComponent(this.consumer)}/${this.issue}`);
      }
    }
    if (known < 0 || !run.live) {
      issueActivity(this.consumer, this.issue)
        .then((actions) => {
          this.#actions = actions;
          this.render();
        })
        .catch(() => {});
    }
    this.render();
  }

  render() {
    const item = store.get('queue', this.consumer)?.items?.find((i) => i.number === this.issue);
    const runs = this.#runs ?? [];
    const shown = pickRun(runs, this.#pinned);
    const title = item?.title ?? shown?.title ?? '';
    const status = item?.status ?? shown?.status;
    const reason = item?.reason ?? shown?.reason ?? '';
    const repo = store.get('consumer', this.consumer)?.repo;
    this.#repo = repo;
    const issueHref = issueUrl(repo, this.issue);
    const number = issueHref
      ? `<a class="num" href="${esc(issueHref)}" target="_blank" rel="noopener">#${this.issue}</a>`
      : `<span class="num">#${this.issue}</span>`;
    const repoHref = repoUrl(repo);
    const name = repoHref
      ? `<a href="${esc(repoHref)}" target="_blank" rel="noopener">${esc(this.consumer)}</a>`
      : esc(this.consumer);
    const facts = shown
      ? `<dl>${runFacts(shown).map((f) => `<dt>${esc(f.label)}</dt><dd>${f.label === 'PR' ? `<a href="${esc(f.value)}" target="_blank" rel="noopener">${esc(f.value)}</a>` : esc(f.value)}</dd>`).join('')}</dl>`
      : `<p class="muted">${this.#runs === null ? 'Loading…' : 'No Run yet.'}</p>`;
    const controls = controlsFor(item, shown, runs[0])
      .map((c) => `<button type="button" data-control="${c}">${CONTROL_LABELS[c]}</button>`)
      .join('');
    const others = runs.filter((r) => r !== shown);
    const earlier = others.length
      ? `<h3>Other Runs</h3><ul>${others.map((r) => `<li><a href="#issue=${encodeURIComponent(this.consumer)}/${this.issue}&run=${encodeURIComponent(r.id)}">${esc(statusWord(r.status))}</a><span class="at">${esc(r.created_at)} · ${esc(r.kind)}</span></li>`).join('')}</ul>`
      : '';
    const timeline = this.#actions === null
      ? '<p class="muted">Loading…</p>'
      : this.#actions.length
        ? `<ul>${this.#actions.map((a) => `<li><span class="at">${esc(a.at)}</span>${esc(actionLine(a))}</li>`).join('')}</ul>`
        : '<p class="muted">Nothing yet.</p>';
    // The log stays in place across renders, so its stream stays open.
    if (!this.shadowRoot.querySelector('.top')) {
      this.shadowRoot.innerHTML = `
        <div class="top"></div>
        <h3>Log</h3>
        <div class="log"></div>
        <div class="bottom"></div>`;
      if (this.#log) this.shadowRoot.querySelector('.log').append(this.#log);
    }
    this.shadowRoot.querySelector('.top').innerHTML = `
      <h2>${number}${esc(title)}</h2>
      <p class="muted">${name}</p>
      ${status ? `<p class="status"><span class="mark ${markOf(status)}"></span><span>${esc(statusWord(status))}${reason ? ` · ${esc(reason)}` : ''}</span></p>` : ''}
      ${controls ? `<p class="controls">${controls}</p>` : ''}
      <h3>${shown && shown.id !== runs[0]?.id ? 'Earlier Run' : 'Latest Run'}</h3>
      ${facts}
      ${earlier}`;
    for (const b of this.shadowRoot.querySelectorAll('.top [data-control]')) {
      b.addEventListener('click', () => this.#control(b, shown));
    }
    this.shadowRoot.querySelector('.bottom').innerHTML = `
      <h3>Activity</h3>
      ${timeline}
      ${this.#error ? `<p class="error" role="alert">${esc(this.#error)}</p>` : ''}`;
    this.#setLog(shown);
  }

  async #control(button, run) {
    button.disabled = true;
    try {
      const item = store.get('queue', this.consumer)?.items?.find((i) => i.number === this.issue);
      await control(button.dataset.control, { consumer: this.consumer, issue: this.issue, run: run?.id, kind: item?.kind });
      this.#error = '';
      this.#actions = await issueActivity(this.consumer, this.issue);
    } catch (err) {
      this.#error = err.message;
    }
    this.render();
  }

  #setLog(run) {
    const log = this.#log;
    if (!log) return;
    if (!run) {
      if (log.hasAttribute('run')) log.removeAttribute('run');
      return;
    }
    if (run.logs_pruned && !log.hasAttribute('pruned')) log.setAttribute('pruned', '');
    if (!run.logs_pruned && log.hasAttribute('pruned')) log.removeAttribute('pruned');
    if (log.getAttribute('run') !== run.id) log.setAttribute('run', run.id);
  }
}

customElements.define('gale-issue-detail', GaleIssueDetail);
