import { GaleElement, sheet } from './base.js';
import { store } from '../store.js';
import { firstRunStep, statusText } from '../credential.js';

import { esc } from '../html.js';

/**
 * The empty app (R-WEB-9): with no Consumers, it asks for a working gale
 * credential first, then offers Add Consumer. Host conditions show as
 * sentences, so the screen is never blank. It hides once a Consumer exists.
 */
class GaleFirstRun extends GaleElement {
  static styles = sheet(`
    :host { display: block; padding: 48px 40px; max-width: 620px; }
    :host([hidden]) { display: none; }
    h2 { font: 700 26px/1.15 var(--display); letter-spacing: -.03em; margin: 0 0 10px; }
    p { margin: 0 0 14px; }
    .why { color: var(--attention); }
    ul { padding: 0; margin: 22px 0 0; list-style: none; display: grid; gap: 8px; }
    li { color: var(--cond-quiet); }
  `);

  #status = null;
  #credential;

  subscribe() {
    this.listen('status', (status) => {
      this.#status = status;
      this.render();
    });
    this.listen('forge', (forge) => {
      if (forge.name !== 'github') return;
      this.#credential = forge.credential;
      this.render();
    });
    this.listen('consumer', () => this.render());
  }

  render() {
    this.hidden = store.all('consumer').length > 0;
    const view = this.#credential;
    const conditions = (this.#status?.hosts ?? []).flatMap((h) => h.conditions ?? []);
    let body;
    switch (firstRunStep(view)) {
      case 'checking':
        body = `<h2>Checking gale's GitHub credential…</h2>
          <p class="muted">gale is asking GitHub whether <code>${esc(view.command ?? 'its Token')}</code> works.</p>`;
        break;
      case 'add':
        body = `<h2>Add your first Consumer</h2>
          <p class="muted">gale can reach GitHub. Add a repo with a spindrift Consumer flake and gale starts working its issues.</p>
          <button type="button" class="primary" data-go="add">Add Consumer</button>`;
        break;
      default:
        body = `<h2>First, give gale a GitHub credential</h2>
          <p class="muted">gale polls your repos with it. A Token from <code>gh auth token</code> or a personal access token will do.</p>
          ${view?.kind ? `<p class="why">${esc(statusText(view))}</p>` : ''}
          <button type="button" class="primary" data-go="settings=github">Set up GitHub</button>`;
    }
    this.shadowRoot.innerHTML = `${body}
      ${conditions.length ? `<ul>${conditions.map((c) => `<li>${esc(c.sentence)}</li>`).join('')}</ul>` : ''}`;
    for (const b of this.shadowRoot.querySelectorAll('[data-go]')) {
      b.addEventListener('click', () => { location.hash = b.dataset.go; });
    }
  }
}

customElements.define('gale-first-run', GaleFirstRun);
