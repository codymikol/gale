import { GaleElement, sheet } from './base.js';
import * as credential from '../credential.js';
import { store } from '../store.js';
import { forgeCredential, scopeKey } from '../secrets.js';

const esc = (s) => String(s ?? '').replace(/[&<>"']/g, (c) => `&#${c.charCodeAt(0)};`);

/**
 * Settings → GitHub (R-WEB-5, R-SEC-5): the gale credential's kind, where
 * its Token comes from, its status, Test, and the shared rate-limit warning
 * under a Token, and each Consumer's Forge credential. It follows
 * `status.credential`; the form keeps what the
 * Operator typed while that updates. The Value field is write-only.
 */
class GaleGithubSettings extends GaleElement {
  static styles = sheet(`
    :host { display: block; }
    form { display: grid; gap: 14px; }
    fieldset { border: 0; padding: 0; margin: 0; display: flex; gap: 14px; }
    legend { font-weight: 500; padding: 0 0 6px; }
    fieldset label { display: inline-flex; gap: 6px; align-items: center; }
    label.field { display: grid; gap: 4px; font-weight: 500; }
    input[type="text"], input[type="password"] {
      font: inherit; color: var(--ink); background: var(--bg); border: 1px solid var(--line);
      border-radius: 8px; padding: 6px 10px;
    }
    input.mono, .mono { font-family: var(--mono); font-size: 13px; }
    .hint { color: var(--muted); font-size: 12px; font-weight: 400; }
    .facts { display: grid; grid-template-columns: auto 1fr; gap: 6px 14px; margin: 0 0 18px; }
    .facts dt { color: var(--muted); }
    .facts dd { margin: 0; word-break: break-all; }
    .status { display: inline-flex; gap: 6px; align-items: center; }
    .mark.ok { --c: var(--queued); } .mark.failed, .mark.missing { --c: var(--attention); }
    .mark.untested { --c: var(--done); }
    .row { display: flex; gap: 8px; align-items: center; flex-wrap: wrap; }
    .err { color: var(--attention); margin: 0; }
    .warn { color: var(--cond-quiet); margin: 0; }
    .note { color: var(--muted); font-size: 13px; border-top: 1px solid var(--line); padding-top: 12px; margin: 18px 0 0; }
    button:disabled { opacity: .45; cursor: default; }
    h3.sub { font-size: 12px; text-transform: uppercase; letter-spacing: .06em; color: var(--muted); margin: 22px 0 8px; }
  `);

  #view = null;
  #error = '';
  #busy = false;

  subscribe() {
    this.listen('status', (status) => {
      this.#view = status.credential ?? null;
      this.#renderFacts();
      this.#ensureForm();
    });
    this.listen('consumer', () => this.#renderForges());
    this.listen('secrets', () => this.#renderForges());
  }

  render() {
    this.shadowRoot.innerHTML = `
      <dl class="facts"></dl>
      <div class="form"></div>
      <div class="forges"></div>
      <p class="note">${esc(credential.RATE_LIMIT_WARNING)}</p>`;
    this.#renderFacts();
    this.#ensureForm();
    this.#renderForges();
  }

  /** Each Consumer's Forge credential (R-WEB-5, R-SEC-6). */
  #renderForges() {
    const slot = this.shadowRoot.querySelector('.forges');
    if (!slot) return;
    const consumers = store.all('consumer').filter((c) => !c.removed)
      .sort((a, b) => a.name.localeCompare(b.name));
    const gale = store.get('secrets', 'gale')?.entries ?? [];
    slot.innerHTML = `
      <h3 class="sub">Each Consumer’s Forge credential</h3>
      ${consumers.length
        ? `<dl class="facts">${consumers.map((c) => {
          const own = store.get('secrets', scopeKey(c.name))?.entries ?? [];
          return `<dt><a href="#consumer=${encodeURIComponent(c.name)}">${esc(c.name)}</a></dt><dd>${esc(forgeCredential(own, gale).text)}</dd>`;
        }).join('')}</dl>`
        : '<p class="hint">No Consumers yet.</p>'}`;
  }

  #renderFacts() {
    const dl = this.shadowRoot.querySelector('.facts');
    if (!dl) return;
    const v = this.#view;
    dl.innerHTML = `
      <dt>Kind</dt><dd>${v?.kind === 'token' ? 'Token' : 'None'}</dd>
      <dt>From</dt><dd class="${v?.from === 'command' ? 'mono' : ''}">${esc(credential.sourceText(v))}</dd>
      <dt>Status</dt><dd><span class="status"><span class="mark ${esc(v?.status ?? 'missing')}"></span>${esc(credential.statusText(v))}</span></dd>
      ${v?.warning ? `<dt></dt><dd class="warn" role="alert">${esc(v.warning)}</dd>` : ''}
      <dt></dt><dd><button type="button" data-act="test" ${this.#busy || !v?.kind ? 'disabled' : ''}>Test</button></dd>`;
    dl.querySelector('[data-act="test"]').addEventListener('click', () => this.#test());
  }

  /** Renders the form once; later status updates leave the Operator's typing alone. */
  #ensureForm() {
    const slot = this.shadowRoot.querySelector('.form');
    if (!slot || slot.querySelector('form')) return;
    const v = this.#view;
    const from = v?.from ?? 'command';
    slot.innerHTML = `
      <form novalidate>
        <fieldset><legend>Kind</legend>
          <label><input type="radio" name="kind" value="token" checked>Token</label>
          <label title="Not available yet"><input type="radio" name="kind" value="app" disabled>GitHub App</label>
        </fieldset>
        <fieldset><legend>The Token comes from</legend>
          <label><input type="radio" name="from" value="command" ${from === 'command' ? 'checked' : ''}>Command</label>
          <label><input type="radio" name="from" value="value" ${from === 'value' ? 'checked' : ''}>Value</label>
        </fieldset>
        <label class="field" data-from="command">Command
          <input type="text" name="command" class="mono" autocomplete="off" spellcheck="false"
            value="${esc(v?.command ?? '')}" placeholder="gh auth token">
          <span class="hint">gale runs this, keeps the token in memory, and runs it again on edit, Test or Refresh, or when GitHub refuses the token. Its output is never shown.</span>
        </label>
        <label class="field" data-from="value">Personal access token
          <input type="password" name="value" autocomplete="off" placeholder="${v?.from === 'value' ? 'Type a new one to replace it' : 'ghp_…'}">
          <span class="hint">Write-only. gale keeps it in a 0600 file under ~/.gale/secrets/ and never shows it again.</span>
        </label>
        <p class="err" role="alert" hidden></p>
        <div class="row"><button type="submit" class="primary" disabled>Save changes</button></div>
      </form>`;
    const form = slot.querySelector('form');
    const update = () => {
      const f = form.elements.from.value;
      for (const el of form.querySelectorAll('[data-from]')) el.hidden = el.dataset.from !== f;
      form.querySelector('[type="submit"]').disabled = !credential.changeFor(this.#view, this.#draft(form));
    };
    form.addEventListener('input', update);
    form.addEventListener('change', update);
    form.addEventListener('submit', (e) => {
      e.preventDefault();
      this.#save(form);
    });
    update();
  }

  #draft(form) {
    return {
      from: form.elements.from.value,
      command: form.elements.command.value,
      value: form.elements.value.value,
    };
  }

  #showError(message) {
    this.#error = message;
    const p = this.shadowRoot.querySelector('.err');
    if (p) {
      p.textContent = message;
      p.hidden = !message;
    }
  }

  async #save(form) {
    const body = credential.changeFor(this.#view, this.#draft(form));
    if (!body) return;
    form.querySelector('[type="submit"]').disabled = true;
    try {
      this.#view = await credential.save(body);
      this.#showError('');
      // Re-render the form from what gale saved, then check it right away.
      this.shadowRoot.querySelector('.form').innerHTML = '';
      this.#ensureForm();
      await this.#test();
    } catch (err) {
      this.#showError(err.message);
      form.querySelector('[type="submit"]').disabled = false;
    }
  }

  async #test() {
    this.#busy = true;
    this.#renderFacts();
    try {
      this.#view = await credential.test();
    } catch (err) {
      this.#showError(err.message);
    } finally {
      this.#busy = false;
      this.#renderFacts();
    }
  }
}

customElements.define('gale-github-settings', GaleGithubSettings);

