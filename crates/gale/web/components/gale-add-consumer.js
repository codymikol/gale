import { GaleElement, sheet } from './base.js';
import { parseRepo, add } from '../consumers.js';

const esc = (s) => String(s ?? '').replace(/[&<>"']/g, (c) => `&#${c.charCodeAt(0)};`);

/**
 * The `#add` panel (R-WEB-4, US-4): one field, `owner/name`. gale records
 * the Consumer at once and clones it in the background, so a successful add
 * opens the new Consumer's panel, where the clone's progress shows.
 */
class GaleAddConsumer extends GaleElement {
  static styles = sheet(`
    :host { display: block; }
    h2 { font: 700 22px/1.2 var(--display); letter-spacing: -.03em; margin: 0 0 6px; }
    form { display: grid; gap: 10px; margin-top: 18px; }
    label { font-weight: 600; }
    input {
      font: inherit; color: var(--ink); background: var(--bg);
      border: 1px solid var(--line); border-radius: 8px; padding: 8px 10px;
    }
    .row { display: flex; gap: 8px; }
    .error { color: var(--attention); margin: 0; }
  `);

  #error = '';
  #busy = false;

  render() {
    this.shadowRoot.innerHTML = `
      <h2>Add Consumer</h2>
      <p class="muted">A GitHub repo with a spindrift Consumer flake at its root. gale clones it, checks it and starts working its issues.</p>
      <form novalidate>
        <label for="repo">Repo</label>
        <input id="repo" name="repo" placeholder="owner/name" autocomplete="off" spellcheck="false" required>
        ${this.#error ? `<p class="error" role="alert">${esc(this.#error)}</p>` : ''}
        <div class="row"><button type="submit" class="primary" ${this.#busy ? 'disabled' : ''}>Add Consumer</button></div>
      </form>`;
    const form = this.shadowRoot.querySelector('form');
    form.addEventListener('submit', (e) => {
      e.preventDefault();
      this.#submit(form.repo.value);
    });
  }

  async #submit(text) {
    const repo = parseRepo(text);
    if (!repo) {
      this.#fail(text, 'Type the repo as owner/name, such as acme/api.');
      return;
    }
    this.#busy = true;
    this.#error = '';
    this.render();
    try {
      const consumer = await add(repo);
      location.hash = `consumer=${encodeURIComponent(consumer.name)}`;
    } catch (err) {
      this.#busy = false;
      this.#fail(text, err.message);
    }
  }

  #fail(text, message) {
    this.#error = message;
    this.render();
    const input = this.shadowRoot.querySelector('input');
    input.value = text;
    input.focus();
  }
}

customElements.define('gale-add-consumer', GaleAddConsumer);
