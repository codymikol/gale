import { GaleElement, sheet } from './base.js';

/**
 * The right-hand panel (R-WEB-1, R-WEB-4), addressed by the URL hash. Each
 * route maps a hash prefix to the element it shows, given the rest of the
 * hash as its attribute; tickets add theirs here. No match, no panel.
 */
export const ROUTES = [
  ['settings=', (rest) => `<gale-settings tab="${encodeURIComponent(rest)}"></gale-settings>`],
];

class GalePanel extends GaleElement {
  static styles = sheet(`
    :host { display: block; border-left: 1px solid var(--line); background: var(--surface); }
    :host([hidden]) { display: none; }
    .bar { display: flex; justify-content: flex-end; padding: 12px 16px 0; }
    .body { padding: 4px 28px 28px; }
    button { border: none; background: none; color: var(--muted); }
  `);

  connectedCallback() {
    this.onHash = () => this.render();
    window.addEventListener('hashchange', this.onHash);
    super.connectedCallback();
  }

  disconnectedCallback() {
    window.removeEventListener('hashchange', this.onHash);
    super.disconnectedCallback();
  }

  render() {
    const hash = decodeURIComponent(location.hash.replace(/^#/, ''));
    const match = ROUTES.find(([prefix]) => hash.startsWith(prefix));
    this.hidden = !match;
    if (!match) {
      this.shadowRoot.innerHTML = '';
      return;
    }
    const [prefix, make] = match;
    this.shadowRoot.innerHTML = `<div class="bar"><button type="button" aria-label="Close">Close</button></div>
      <div class="body">${make(hash.slice(prefix.length))}</div>`;
    this.shadowRoot.querySelector('button').addEventListener('click', () => {
      history.pushState(null, '', location.pathname + location.search);
      this.render();
    });
  }
}

customElements.define('gale-panel', GalePanel);
