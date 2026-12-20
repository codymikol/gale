import { GaleElement, sheet } from './base.js';
import { capacitySentence, usedFraction } from '../capacity.js';

const esc = (s) => String(s).replace(/[&<>"]/g, (c) => `&#${c.charCodeAt(0)};`);

/**
 * Capacity as a sentence with a hairline bar (R-WEB-1), following the
 * `status` snapshot. A Host condition, such as no container runtime, shows
 * as its sentence (R-WEB-9). Clicking opens the `#capacity` panel.
 */
export class GaleCapacity extends GaleElement {
  static styles = sheet(`
    :host { display: block; min-width: 0; cursor: pointer; }
    p { margin: 0; color: var(--muted); }
    p b { color: var(--ink); font-weight: 600; }
    .condition { color: var(--attention); }
    .hair { height: 1px; background: var(--line); margin-top: 6px; max-width: 360px; }
    .hair span { display: block; height: 1px; background: var(--ink); }
    .hair.over span { background: var(--attention); }
  `);

  #host = null;

  connectedCallback() {
    this.onclick = () => { location.hash = 'capacity'; };
    super.connectedCallback();
  }

  subscribe() {
    this.listen('status', (status) => {
      this.#host = status.hosts?.find((h) => h.name === 'local') ?? status.hosts?.[0] ?? null;
      this.render();
    });
  }

  render() {
    const host = this.#host;
    if (!host) {
      this.shadowRoot.innerHTML = '';
      return;
    }
    const others = (host.conditions ?? []).filter((c) => host.capacity_bytes != null || c !== host.conditions[0]);
    const over = host.capacity_bytes != null && host.used_bytes > host.capacity_bytes;
    const sentence = capacitySentence(host);
    this.shadowRoot.innerHTML = `
      <p class="${host.capacity_bytes == null ? 'condition' : ''}">${esc(sentence)}</p>
      ${others.map((c) => `<p class="condition">${esc(c.sentence)}</p>`).join('')}
      <div class="hair${over ? ' over' : ''}"><span style="width:${(usedFraction(host) * 100).toFixed(1)}%"></span></div>`;
  }
}

customElements.define('gale-capacity', GaleCapacity);
