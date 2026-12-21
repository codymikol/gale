import { GaleElement, sheet } from './base.js';
import { applyTheme } from '../theme.js';
import { filters } from '../queue.js';
import { store } from '../store.js';
import { Notifier, attentionCount, faviconHref, titleText } from '../notices.js';

/**
 * The app root (R-WEB-1, R-WEB-8): the header (with the text filter), the
 * state filter, the issue list and the right-hand panel. Its host carries the colour
 * tokens; see tokens.js.
 */
class GaleApp extends GaleElement {
  static styles = sheet(`
    :host { display: flex; flex-direction: column; min-height: 100vh; }
    header {
      display: grid; grid-template-columns: auto 1fr minmax(140px, 240px) auto auto;
      gap: 24px; align-items: center; padding: 18px 40px 16px;
    }
    .wordmark { font: 700 22px/1 var(--display); letter-spacing: -.03em; margin: 0; }
    nav { display: contents; }
    input[type=search] {
      font: inherit; color: var(--ink); background: var(--surface);
      border: 1px solid var(--line); border-radius: 8px; padding: 6px 10px; min-width: 0;
    }
    .body { flex: 1; display: grid; grid-template-columns: 1fr; border-top: 1px solid var(--line); }
    .body:has(gale-panel:not([hidden])) { grid-template-columns: 1fr minmax(360px, 520px); }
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

  subscribe() {
    // Tab signals (R-NOT-2) and browser notifications (R-NOT-3).
    const signal = () => this.#signal();
    this.listen('queue', signal);
    this.listen('consumer', signal);
    this.listen('reset', signal);
    const notifier = new Notifier();
    this.listen('notices', (snapshot) => notifier.onSnapshot(snapshot));
  }

  #signal() {
    const queues = new Map(store.all('queue').map((q) => [q.consumer, q]));
    const n = attentionCount(store.all('consumer'), queues);
    document.title = titleText(n);
    let icon = document.querySelector('link[rel="icon"]');
    if (!icon) {
      icon = document.createElement('link');
      icon.rel = 'icon';
      document.head.append(icon);
    }
    const href = faviconHref(n);
    if (icon.getAttribute('href') !== href) icon.setAttribute('href', href);
  }

  render() {
    this.shadowRoot.innerHTML = `
      <header>
        <h1 class="wordmark">gale</h1>
        <gale-capacity></gale-capacity>
        <input type="search" placeholder="Filter issues" aria-label="Filter issues">
        <button type="button" data-go="settings=github">Settings</button>
        <button type="button" class="primary" data-go="add">Add Consumer</button>
      </header>
      <div class="body"><main><gale-first-run></gale-first-run><gale-state-filter></gale-state-filter><gale-issue-list></gale-issue-list></main><gale-panel></gale-panel></div>`;
    for (const b of this.shadowRoot.querySelectorAll('[data-go]')) {
      b.addEventListener('click', () => { location.hash = b.dataset.go; });
    }
    const search = this.shadowRoot.querySelector('input[type=search]');
    search.value = filters.text;
    search.addEventListener('input', () => filters.set({ text: search.value }));
  }
}

customElements.define('gale-app', GaleApp);
