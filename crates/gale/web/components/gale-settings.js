import { GaleElement, sheet } from './base.js';
import { SETTINGS_TABS } from '../routes.js';

/**
 * Settings (R-WEB-5): one panel of tabbed forms, at `#settings=<tab>`.
 * Each tab is its own element; tabs not built yet say so.
 */
const TAB_ELEMENTS = {
  secrets: 'gale-secrets-settings',
};

class GaleSettings extends GaleElement {
  static observedAttributes = ['tab'];

  static styles = sheet(`
    h2 { font: 700 26px/1.1 var(--display); letter-spacing: -.03em; margin: 0 0 14px; }
    nav { display: flex; gap: 4px; border-bottom: 1px solid var(--line); margin-bottom: 18px; }
    nav a {
      color: var(--muted); text-decoration: none; padding: 8px 10px; margin-bottom: -1px;
      border-bottom: 2px solid transparent;
    }
    nav a[aria-current="page"] { color: var(--ink); border-bottom-color: var(--ink); }
    nav a:focus-visible { outline: 2px solid var(--live); outline-offset: 2px; }
  `);

  attributeChangedCallback() {
    if (this.isConnected) this.render();
  }

  render() {
    const tab = this.getAttribute('tab') ?? SETTINGS_TABS[0][0];
    const tag = TAB_ELEMENTS[tab];
    this.shadowRoot.innerHTML = `
      <h2>Settings</h2>
      <nav aria-label="Settings tabs">
        ${SETTINGS_TABS.map(([id, label]) =>
          `<a href="#settings=${id}" ${id === tab ? 'aria-current="page"' : ''}>${label}</a>`).join('')}
      </nav>
      <section>${tag ? `<${tag}></${tag}>` : '<p class="muted">Not available yet.</p>'}</section>`;
  }
}

customElements.define('gale-settings', GaleSettings);
