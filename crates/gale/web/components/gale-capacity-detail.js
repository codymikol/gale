import { GaleElement, sheet } from './base.js';
import { capacitySentence, splitRows, candidateFacts, gib, setGalePaused } from '../capacity.js';

const esc = (s) => String(s ?? '').replace(/[&<>"']/g, (c) => `&#${c.charCodeAt(0)};`);

/** Verdicts that mean the candidate launched (or is launching). */
const LAUNCHED = new Set(['launch']);

/**
 * The `#capacity` panel (R-WEB-4, US-11, G-2), following `status`: the
 * Capacity sentence, Pause all / Resume all, then per Host the split of
 * Capacity (each live Run's Footprint, the Prepare reservation, held
 * Capacity naming its candidate, what is free), then the candidates of the
 * last admission pass in walk order with position, Kind, tier, Footprint
 * and verdict.
 */
export class GaleCapacityDetail extends GaleElement {
  static styles = sheet(`
    :host { display: block; }
    h2 { font: 700 24px/1.15 var(--display); letter-spacing: -.03em; margin: 0 0 6px; }
    h3 { font-size: 12px; text-transform: uppercase; letter-spacing: .06em; color: var(--muted); margin: 26px 0 8px; }
    .controls { margin-top: 12px; display: flex; gap: 10px; align-items: center; }
    .cond { color: var(--attention); margin: 6px 0 0; }
    table { width: 100%; border-collapse: collapse; font-variant-numeric: tabular-nums; }
    td { padding: 5px 0; border-bottom: 1px solid var(--line); vertical-align: baseline; }
    td.n { text-align: right; white-space: nowrap; padding-left: 12px; }
    tr.free td { color: var(--muted); }
    tr.over td { color: var(--attention); }
    ol { list-style: none; margin: 0; padding: 0; display: grid; gap: 10px; }
    li { display: grid; grid-template-columns: 2.2em 1fr; gap: 0 8px; }
    .pos { color: var(--muted); font-variant-numeric: tabular-nums; text-align: right; }
    .facts { color: var(--muted); }
    .verdict { grid-column: 2; }
    .verdict.wait { color: var(--cond-quiet); }
    a { color: inherit; }
    .error { color: var(--attention); }
  `);

  #status = null;
  #busy = false;
  #error = '';

  subscribe() {
    this.listen('status', (status) => {
      this.#status = status;
      this.render();
    });
  }

  render() {
    const status = this.#status;
    if (!status) {
      this.shadowRoot.innerHTML = '<h2>Capacity</h2><p class="muted">Loading…</p>';
      return;
    }
    const hosts = status.hosts ?? [];
    // Resume all also lifts a host-tainted pause (R-RUN-5).
    const paused = Boolean(status.paused) || hosts.some((h) => h.tainted);
    this.shadowRoot.innerHTML = `
      <h2>Capacity</h2>
      <div class="controls">
        <button type="button" data-pause ${this.#busy ? 'disabled' : ''}>${paused ? 'Resume all' : 'Pause all'}</button>
        ${status.paused ? '<span class="muted">gale is Paused: nothing new launches.</span>' : ''}
      </div>
      ${this.#error ? `<p class="error" role="alert">${esc(this.#error)}</p>` : ''}
      ${hosts.map((h) => this.host(h, hosts.length > 1)).join('')}`;
    this.shadowRoot.querySelector?.('[data-pause]')?.addEventListener('click', () => this.#toggle(!paused));
  }

  host(h, named) {
    const rows = splitRows(h)
      .map((r) => {
        const cls = r.label === 'Free' ? 'free' : r.label === 'Over-committed' ? 'over' : '';
        return `<tr class="${cls}"><td>${esc(r.label)}</td><td class="n">${gib(r.bytes)} GiB</td></tr>`;
      })
      .join('');
    const candidates = h.candidates ?? [];
    const list = candidates.length
      ? `<ol>${candidates.map((c) => `<li>
          <span class="pos">${c.position}.</span>
          <span><a href="#issue=${encodeURIComponent(c.consumer)}/${c.issue}">${esc(c.consumer)}#${c.issue}</a>
            ${esc(c.title)} <span class="facts">${esc(candidateFacts(c))}</span></span>
          <span class="verdict${LAUNCHED.has(c.verdict?.code) ? '' : ' wait'}">${esc(c.verdict?.sentence)}</span>
        </li>`).join('')}</ol>`
      : '<p class="muted">No candidates: nothing in any Queue is waiting to launch.</p>';
    const others = (h.conditions ?? []).filter((c) => c.code !== 'paused');
    return `
      ${named ? `<h3>${esc(h.name)}</h3>` : ''}
      <p>${esc(capacitySentence(h))}</p>
      ${others.map((c) => `<p class="cond">${esc(c.sentence)}</p>`).join('')}
      <h3>Split</h3>
      ${rows ? `<table>${rows}</table>` : '<p class="muted">Nothing uses Capacity.</p>'}
      <h3>Walk order</h3>
      ${list}`;
  }

  async #toggle(paused) {
    this.#busy = true;
    this.#error = '';
    this.render();
    try {
      await setGalePaused(paused);
    } catch (err) {
      this.#error = err.message;
    }
    this.#busy = false;
    this.render();
  }
}

customElements.define('gale-capacity-detail', GaleCapacityDetail);
