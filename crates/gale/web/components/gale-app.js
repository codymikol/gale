import { GaleElement, sheet } from './base.js';
import { applyTheme } from '../theme.js';

/**
 * The app root (R-WEB-1, R-WEB-8): the header and, later, the state filter,
 * the issue list and the right-hand panel. Its host carries the colour
 * tokens; see tokens.js.
 */
class GaleApp extends GaleElement {
  static styles = sheet(`
    :host { display: block; min-height: 100vh; }
    header {
      display: grid; grid-template-columns: auto 1fr auto auto;
      gap: 24px; align-items: center; padding: 18px 40px 16px;
    }
    .wordmark { font: 700 22px/1 var(--display); letter-spacing: -.03em; margin: 0; }
    nav { display: contents; }
  `);

  connectedCallback() {
    this.onTheme = () => applyTheme(this);
    window.addEventListener('gale-theme', this.onTheme);
    applyTheme(this);
    super.connectedCallback();
  }

  disconnectedCallback() {
    window.removeEventListener('gale-theme', this.onTheme);
    super.disconnectedCallback();
  }

  render() {
    this.shadowRoot.innerHTML = `
      <header>
        <h1 class="wordmark">gale</h1>
        <gale-capacity></gale-capacity>
        <button type="button" data-go="settings=github">Settings</button>
        <button type="button" class="primary" data-go="add">Add Consumer</button>
      </header>
      <main></main>
      <gale-panel></gale-panel>`;
    for (const b of this.shadowRoot.querySelectorAll('[data-go]')) {
      b.addEventListener('click', () => { location.hash = b.dataset.go; });
    }
  }
}

customElements.define('gale-app', GaleApp);
