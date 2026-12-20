import { GaleElement, sheet } from './base.js';
import { parseRoute } from '../routes.js';

/**
 * The right-hand panel (R-WEB-1, R-WEB-4). It follows the URL hash and
 * shows the element for the route; with no route it is hidden. Routes
 * without an element yet show nothing.
 */
class GalePanel extends GaleElement {
  static styles = sheet(`
    :host { display: block; }
    :host([hidden]) { display: none; }
    aside {
      position: fixed; top: 0; right: 0; bottom: 0; width: min(600px, 100vw);
      overflow-y: auto; background: var(--surface); border-left: 1px solid var(--line);
      box-shadow: -12px 0 32px -24px var(--shadow); padding: 20px 28px 40px;
    }
    .close { position: absolute; top: 16px; right: 20px; }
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
    const route = parseRoute(location.hash);
    this.hidden = !route;
    if (!route) {
      this.shadowRoot.innerHTML = '';
      this.route = null;
      return;
    }
    // Re-route within Settings by switching tabs, keeping the element.
    const current = this.shadowRoot.querySelector('gale-settings');
    if (route.name === 'settings' && current) {
      current.setAttribute('tab', route.tab);
      return;
    }
    this.shadowRoot.innerHTML = `
      <aside aria-label="Panel">
        <button type="button" class="close" aria-label="Close">Close</button>
        <div class="body"></div>
      </aside>`;
    this.shadowRoot.querySelector('.close').addEventListener('click', () => {
      history.pushState(null, '', location.pathname + location.search);
      this.render();
    });
    const body = this.shadowRoot.querySelector('.body');
    if (route.name === 'settings') {
      const settings = document.createElement('gale-settings');
      settings.setAttribute('tab', route.tab);
      body.append(settings);
    }
  }
}

customElements.define('gale-panel', GalePanel);
