import { GaleElement, sheet } from './base.js';
import { parseRoute } from '../routes.js';

/** Points a `<gale-settings>` at the route's tab, and the Forge it names. */
function aim(el, route) {
  if (route.forge) el.setAttribute('forge', route.forge);
  else el.removeAttribute('forge');
  el.setAttribute('tab', route.tab);
}

/**
 * The right-hand panel (R-WEB-1, R-WEB-4). It follows the URL hash, parsed
 * by `parseRoute` in routes.js, and shows the element `PANELS` gives for the
 * route's name; tickets add theirs there. No route, or a route with no
 * element yet, and the panel is hidden.
 */
export const PANELS = {
  settings: (route) => {
    const el = document.createElement('gale-settings');
    aim(el, route);
    return el;
  },
  add: () => document.createElement('gale-add-consumer'),
  issue: (route) => {
    const el = document.createElement('gale-issue-detail');
    el.setAttribute('consumer', route.consumer);
    el.setAttribute('issue', String(route.issue));
    if (route.run) el.setAttribute('run', route.run);
    return el;
  },
  capacity: () => document.createElement('gale-capacity-detail'),
  consumer: (route) => {
    const el = document.createElement('gale-consumer-detail');
    el.setAttribute('name', route.consumer);
    return el;
  },
};

class GalePanel extends GaleElement {
  static styles = sheet(`
    :host { display: block; border-left: 1px solid var(--line); background: var(--surface); }
    :host([hidden]) { display: none; }
    .bar { display: flex; justify-content: flex-end; padding: 12px 16px 0; }
    .body { padding: 4px 28px 28px; }
    .close { border: none; background: none; color: var(--muted); }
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
    const make = route && PANELS[route.name];
    this.hidden = !make;
    if (!make) {
      this.shadowRoot.innerHTML = '';
      return;
    }
    // Moving between Settings tabs keeps the element and switches its tab.
    const current = this.shadowRoot.querySelector('gale-settings');
    if (route.name === 'settings' && current) {
      aim(current, route);
      return;
    }
    this.shadowRoot.innerHTML = `
      <aside aria-label="Panel">
        <div class="bar"><button type="button" class="close" aria-label="Close">Close</button></div>
        <div class="body"></div>
      </aside>`;
    this.shadowRoot.querySelector('.close').addEventListener('click', () => {
      history.pushState(null, '', location.pathname + location.search);
      this.render();
    });
    this.shadowRoot.querySelector('.body').append(make(route));
  }
}

customElements.define('gale-panel', GalePanel);
