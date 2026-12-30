import { GaleElement, sheet } from './base.js';
import * as credential from '../credential.js';
import { store } from '../store.js';
import { forgeCredential, scopeKey, GITHUB } from '../secrets.js';
import './gale-secrets-settings.js';

import { esc } from '../html.js';
import { attentionText, bannerText, ledgerRow, opensOn } from '../forges.js';

const consumerLink = (name) => `<a href="#consumer=${encodeURIComponent(name)}">${esc(name)}</a>`;

/**
 * Settings → Forges (R-WEB-5, R-SEC-5): a ledger of the `forge` snapshots
 * and, below it, the detail of one: the one picked or interacted with here,
 * else the one the `forge` attribute names, else the first with a problem, else
 * `github`.
 *
 * GitHub's detail has the gale credential's kind (Token or GitHub App), its
 * fields, status, Test and Refresh installations; for an App, its
 * installations (owner, Consumers covered, requests left this hour) and the
 * owners with no installation along with the Consumers that makes
 * Unreachable; the Forge's GH_TOKEN; each of its Consumers' Forge
 * credential; and the rate-limit warning when both use one Token. The form
 * keeps what the Operator typed while snapshots update. The Value and the
 * private key are write-only.
 */
class GaleForges extends GaleElement {
  static observedAttributes = ['forge'];

  static styles = sheet(`
    :host { display: block; }
    form { display: grid; gap: 14px; }
    fieldset { border: 0; padding: 0; margin: 0; display: flex; gap: 14px; }
    legend { font-weight: 500; padding: 0 0 6px; }
    fieldset label { display: inline-flex; gap: 6px; align-items: center; }
    label.field { display: grid; gap: 4px; font-weight: 500; }
    input[type="text"], input[type="password"], textarea {
      font: inherit; color: var(--ink); background: var(--bg); border: 1px solid var(--line);
      border-radius: 8px; padding: 6px 10px;
    }
    textarea { min-height: 5.5em; resize: vertical; }
    input.mono, textarea.mono, .mono { font-family: var(--mono); font-size: 13px; }
    .hint { color: var(--muted); font-size: 12px; font-weight: 400; }
    .facts { display: grid; grid-template-columns: auto 1fr; gap: 6px 14px; margin: 0 0 18px; }
    .facts dt { color: var(--muted); }
    .facts dd { margin: 0; word-break: break-all; }
    .status { display: inline-flex; gap: 6px; align-items: center; }
    .mark.ok { --c: var(--queued); } .mark.failed, .mark.missing { --c: var(--attention); }
    .mark.untested, .mark.none { --c: var(--done); }
    .row { display: flex; gap: 8px; align-items: center; flex-wrap: wrap; }
    .err { color: var(--attention); margin: 0; }
    .warn { color: var(--cond-quiet); margin: 0; }
    .note { color: var(--muted); font-size: 13px; border-top: 1px solid var(--line); padding-top: 12px; margin: 18px 0 0; }
    button:disabled { opacity: .45; cursor: default; }
    h3.sub { font-size: 12px; text-transform: uppercase; letter-spacing: .06em; color: var(--muted); margin: 22px 0 8px; }
    table { border-collapse: collapse; width: 100%; font-variant-numeric: tabular-nums; }
    th, td { text-align: left; padding: 4px 10px 4px 0; border-bottom: 1px solid var(--line); vertical-align: top; }
    th { color: var(--muted); font-weight: 500; font-size: 12px; }
    td.num { text-align: right; }
    .head { display: flex; justify-content: space-between; align-items: center; margin: 0 0 12px; }
    .attention { color: var(--attention); }
    .ledger .idle, .ledger .idle .hint { color: var(--muted); }
    .ledger tbody tr { cursor: pointer; }
    .ledger tr.selected td { background: var(--sel); }
    .ledger td:first-child { padding-left: 6px; }
    .detail { border-top: 2px solid var(--ink); margin-top: 18px; padding-top: 14px; }
    .title { font: 700 18px/1.1 var(--display); letter-spacing: -.02em; margin: 0 0 12px; }
    .banner { border: 1px solid var(--line); border-left: 3px solid var(--attention); border-radius: 8px; padding: 10px 12px; margin: 0 0 16px; }
    .pick { border: 0; background: none; padding: 0; font-weight: 600; color: inherit; }
  `);

  #view = null;
  #error = '';
  #busy = false;
  #picked = null;

  attributeChangedCallback(name, old, value) {
    if (old !== value) this.#picked = null;
    if (this.isConnected) this.#renderSelection();
  }

  subscribe() {
    this.listen('forge', (forge) => {
      this.#renderSelection();
      if (forge.name !== GITHUB.forge) return;
      this.#view = forge.credential;
      this.#renderFacts();
      this.#ensureForm();
      this.#renderInstallations();
      this.#renderForges();
      this.#renderNote();
    });
    this.listen('consumer', () => {
      this.#renderOverview();
      this.#renderInstallations();
      this.#renderForges();
    });
    this.listen('secrets', () => this.#renderForges());
  }

  render() {
    this.shadowRoot.innerHTML = `
      <div class="head"><span class="attention" role="status"></span><button type="button" disabled>+ Add Forge</button></div>
      <table class="ledger">
        <thead><tr><th>Forge</th><th>Health</th><th>Poll</th><th>Consumers</th></tr></thead>
        <tbody></tbody>
      </table>
      <div class="detail">
        <h3 class="title"></h3>
        <p class="banner" role="alert" hidden></p>
        <dl class="facts overview"></dl>
        <div class="github">
          <h3 class="sub">gale credential</h3>
          <dl class="facts credential"></dl>
          <div class="form"></div>
          <h3 class="sub">GH_TOKEN</h3>
          <gale-secrets-settings forge="github"></gale-secrets-settings>
          <div class="installations"></div>
          <div class="forges"></div>
          <p class="note"></p>
        </div>
      </div>`;
    this.shadowRoot.querySelector('tbody').addEventListener('click', (e) => {
      const row = e.target.closest('tr[data-forge]');
      if (!row) return;
      this.#picked = row.dataset.forge;
      this.#renderSelection();
    });
    // A half-typed form or a Test result must not be swapped out by a health change.
    const pin = () => {
      // Not `#selected()` alone: its `github` fallback may precede any snapshot.
      this.#picked ??= store.get('forge', this.#selected())?.name ?? null;
    };
    for (const type of ['focusin', 'pointerdown']) this.shadowRoot.querySelector('.detail').addEventListener(type, pin);
    this.#renderSelection();
    this.#renderFacts();
    this.#ensureForm();
    this.#renderInstallations();
    this.#renderForges();
    this.#renderNote();
  }

  #forges() {
    return store.all('forge').sort((a, b) => a.name.localeCompare(b.name));
  }

  #selected() {
    return this.#picked ?? opensOn(this.#forges(), this.getAttribute('forge'));
  }

  #renderSelection() {
    this.#renderLedger();
    this.#renderOverview();
  }

  /** The selected Forge's detail; only GitHub has anything beyond the overview. */
  #renderOverview() {
    const name = this.#selected();
    this.shadowRoot.querySelector('.title').textContent = name;
    this.shadowRoot.querySelector('.github').hidden = name !== GITHUB.forge;
    const dl = this.shadowRoot.querySelector('.overview');
    const f = store.get('forge', name);
    const banner = this.shadowRoot.querySelector('.banner');
    const text = f ? bannerText(f) : '';
    banner.hidden = !text;
    // An unchanged alert is left alone, or every poll would announce it again.
    if (banner.textContent !== text) banner.textContent = text;
    if (!f) {
      dl.innerHTML = '';
      return;
    }
    const r = ledgerRow(f);
    const consumers = this.#consumers(name).map((c) => consumerLink(c.name)).join(', ');
    const stretched = r.stretched ? ', stretched to stay within a rate limit' : '';
    dl.innerHTML = `
      <dt>Base URL</dt><dd class="mono">${esc(r.base)}</dd>
      <dt>Health</dt><dd><span class="status"><span class="mark ${r.mark}"></span>${r.word}</span></dd>
      <dt>Poll</dt><dd class="${r.warn ? 'warn' : ''}">${r.idle ? r.interval : `Every ${r.interval}${stretched}`}${r.warn ? '. Issues may take a while to start.' : ''}</dd>
      <dt>Consumers</dt><dd>${consumers || '<span class="hint">None</span>'}</dd>`;
  }

  #renderLedger() {
    const forges = this.#forges();
    this.shadowRoot.querySelector('.attention').textContent = attentionText(forges);
    const body = this.shadowRoot.querySelector('tbody');
    const selected = this.#selected();
    const focused = this.shadowRoot.activeElement?.closest('tr[data-forge]')?.dataset.forge;
    body.innerHTML = forges.map(ledgerRow).map((r) => {
      const on = r.name === selected;
      const classes = [r.idle && 'idle', on && 'selected'].filter(Boolean).join(' ');
      return `
      <tr data-forge="${esc(r.name)}"${classes ? ` class="${classes}"` : ''}>
        <td><button type="button" class="pick"${on ? ' aria-current="true"' : ''}>${esc(r.name)}</button><br><span class="hint mono">${esc(r.base)}</span></td>
        <td><span class="status"><span class="mark ${r.mark}"></span>${r.word}</span></td>
        <td class="${r.warn ? 'warn' : ''}">${r.interval}${r.stretched ? '<br><span class="hint">rate-limited</span>' : ''}</td>
        <td>${r.consumers}</td>
      </tr>`;
    }).join('');
    // Rewriting the rows drops the keyboard user's place in them.
    if (focused) [...body.querySelectorAll('tr')].find((tr) => tr.dataset.forge === focused)?.querySelector('button').focus();
  }

  #consumers(forge = GITHUB.forge) {
    return store.all('consumer').filter((c) => !c.removed && c.forge === forge)
      .sort((a, b) => a.name.localeCompare(b.name));
  }

  /** The shared rate-limit warning, when polling and Runs use one Token (R-WEB-5). */
  #renderNote() {
    const p = this.shadowRoot.querySelector('.note');
    if (!p) return;
    const shared = Boolean(store.get('forge', GITHUB.forge)?.shared_token);
    p.hidden = !shared;
    p.textContent = shared ? credential.RATE_LIMIT_WARNING : '';
  }

  /** The App's installations and the owners it does not cover (R-WEB-5). */
  #renderInstallations() {
    const slot = this.shadowRoot.querySelector('.installations');
    if (!slot) return;
    const v = this.#view;
    if (v?.kind !== 'app') {
      slot.innerHTML = '';
      return;
    }
    const consumers = this.#consumers();
    const rows = credential.installationRows(v, consumers);
    const uncovered = credential.uncoveredOwners(v, consumers);
    const tokenWord = (r) => (r.token === 'failed' ? `Mint failed: ${r.reason ?? ''}` : r.token === 'ok' ? 'Minted' : 'Not minted yet');
    slot.innerHTML = `
      <h3 class="sub">Installations</h3>
      ${!v.installations
        ? '<p class="hint">Not listed yet. Refresh installations to list them.</p>'
        : rows.length
          ? `<table>
              <thead><tr><th>Owner</th><th>Consumers covered</th><th class="num">Requests left this hour</th><th>Token</th></tr></thead>
              <tbody>${rows.map((r) => `<tr>
                <td>${esc(r.owner)}</td>
                <td>${r.consumers.length ? r.consumers.map(consumerLink).join(', ') : '<span class="hint">None</span>'}</td>
                <td class="num">${r.requestsLeft ?? '—'}</td>
                <td><span class="status"><span class="mark ${esc(r.token)}"></span>${esc(tokenWord(r))}</span></td>
              </tr>`).join('')}</tbody>
            </table>`
          : '<p class="hint">The App is not installed anywhere yet.</p>'}
      ${uncovered.length
        ? `<h3 class="sub">Owners with no installation</h3>
           <dl class="facts">${uncovered.map((u) => `<dt>${esc(u.owner)}</dt><dd>Unreachable: ${u.consumers.map(consumerLink).join(', ')}</dd>`).join('')}</dl>
           <p class="hint">Install the App for these owners on GitHub, then Refresh installations.</p>`
        : ''}`;
  }

  /** Each Consumer's Forge credential (R-WEB-5, R-SEC-6). */
  #renderForges() {
    const slot = this.shadowRoot.querySelector('.forges');
    if (!slot) return;
    const consumers = this.#consumers();
    const forge = store.get('secrets', scopeKey(GITHUB))?.entries ?? [];
    slot.innerHTML = `
      <h3 class="sub">Each Consumer’s Forge credential</h3>
      ${consumers.length
        ? `<dl class="facts">${consumers.map((c) => {
          const own = store.get('secrets', scopeKey(c.name))?.entries ?? [];
          const app = credential.appForge(this.#view, c.repo);
          return `<dt>${consumerLink(c.name)}</dt><dd>${esc(forgeCredential(own, forge, app).text)}</dd>`;
        }).join('')}</dl>`
        : '<p class="hint">No Consumers yet.</p>'}`;
  }

  #renderFacts() {
    const dl = this.shadowRoot.querySelector('.credential');
    if (!dl) return;
    const v = this.#view;
    const app = v?.kind === 'app';
    const unused = ['failed', 'missing'].includes(v?.status) && store.get('forge', GITHUB.forge)?.consumers === 0;
    dl.innerHTML = `
      <dt>Kind</dt><dd>${esc(credential.kindText(v))}</dd>
      ${app && v.bot ? `<dt>Runs push as</dt><dd>${esc(v.bot)}</dd>` : ''}
      <dt>${app ? 'Private key' : 'From'}</dt><dd class="${v?.from === 'command' ? 'mono' : ''}">${esc(credential.sourceText(v))}</dd>
      <dt>Status</dt><dd><span class="status"><span class="mark ${esc(v?.status ?? 'missing')}"></span>${esc(credential.statusText(v))}</span>${unused ? ' <span class="hint">· not a problem until a Consumer uses this Forge</span>' : ''}</dd>
      ${v?.warning ? `<dt></dt><dd class="warn" role="alert">${esc(v.warning)}</dd>` : ''}
      <dt></dt><dd class="row">
        <button type="button" data-act="test" ${this.#busy || !v?.kind ? 'disabled' : ''}>Test</button>
        ${app ? `<button type="button" data-act="refresh" ${this.#busy ? 'disabled' : ''}>Refresh installations</button>` : ''}
      </dd>`;
    dl.querySelector('[data-act="test"]').addEventListener('click', () => this.#check('test'));
    dl.querySelector('[data-act="refresh"]')?.addEventListener('click', () => this.#check('refresh'));
  }

  /** Renders the form once; later status updates leave the Operator's typing alone. */
  #ensureForm() {
    const slot = this.shadowRoot.querySelector('.form');
    const v = this.#view;
    // Nothing to fill it from until the first snapshot, and it renders only once.
    if (!slot || !v || slot.querySelector('form')) return;
    const kind = v.kind ?? 'token';
    const from = v.from ?? 'command';
    const keyHas = kind === 'app' && v?.from === 'value';
    slot.innerHTML = `
      <form novalidate>
        <fieldset><legend>Kind</legend>
          <label><input type="radio" name="kind" value="token" ${kind === 'token' ? 'checked' : ''}>Token</label>
          <label><input type="radio" name="kind" value="app" ${kind === 'app' ? 'checked' : ''}>GitHub App</label>
        </fieldset>
        <label class="field" data-kind="app">App ID
          <input type="text" name="app_id" inputmode="numeric" autocomplete="off" value="${esc(v?.app_id ?? '')}" placeholder="123456">
          <span class="hint">From the App's settings page on GitHub. gale lists its installations and mints a 1-hour token per owner, re-minted about every 45 minutes.</span>
        </label>
        <fieldset><legend><span data-kind="token">The Token comes from</span><span data-kind="app">The private key comes from</span></legend>
          <label><input type="radio" name="from" value="command" ${from === 'command' ? 'checked' : ''}>Command</label>
          <label><input type="radio" name="from" value="value" ${from === 'value' ? 'checked' : ''}>Value</label>
        </fieldset>
        <label class="field" data-from="command">Command
          <input type="text" name="command" class="mono" autocomplete="off" spellcheck="false"
            value="${esc(v?.command ?? '')}" placeholder="${kind === 'app' ? 'op read op://vault/gale-app/key' : 'gh auth token'}">
          <span class="hint">gale runs this, keeps what it prints in memory, and runs it again on edit, Test or Refresh. Its output is never shown.</span>
        </label>
        <label class="field" data-from="value" data-kind="token">Personal access token
          <input type="password" name="value" autocomplete="off" placeholder="${kind === 'token' && v?.from === 'value' ? 'Type a new one to replace it' : 'ghp_…'}">
          <span class="hint">Write-only. gale keeps it in a 0600 file under ~/.gale/secrets/ and never shows it again.</span>
        </label>
        <label class="field" data-from="value" data-kind="app">Private key
          <textarea name="key" class="mono" autocomplete="off" spellcheck="false"
            placeholder="${keyHas ? 'Paste a new key to replace it' : '-----BEGIN RSA PRIVATE KEY-----'}"></textarea>
          <span class="hint">Write-only. gale keeps it in a 0600 file under ~/.gale/secrets/ and never shows it again.</span>
        </label>
        <p class="err" role="alert" hidden></p>
        <div class="row"><button type="submit" class="primary" disabled>Save changes</button></div>
      </form>`;
    const form = slot.querySelector('form');
    const update = () => {
      const k = form.elements.kind.value;
      const f = form.elements.from.value;
      for (const el of form.querySelectorAll('[data-kind], [data-from]')) {
        el.hidden = Boolean((el.dataset.kind && el.dataset.kind !== k) || (el.dataset.from && el.dataset.from !== f));
      }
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
    const kind = form.elements.kind.value;
    return {
      kind,
      app_id: form.elements.app_id.value,
      from: form.elements.from.value,
      command: form.elements.command.value,
      value: kind === 'app' ? form.elements.key.value : form.elements.value.value,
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
      await this.#check('test');
    } catch (err) {
      this.#showError(err.message);
      form.querySelector('[type="submit"]').disabled = false;
    }
  }

  /** Test, or Refresh installations. */
  async #check(what) {
    this.#busy = true;
    this.#renderFacts();
    try {
      this.#view = await (what === 'refresh' ? credential.refresh() : credential.test());
    } catch (err) {
      this.#showError(err.message);
    } finally {
      this.#busy = false;
      this.#renderFacts();
      this.#renderInstallations();
      this.#renderForges();
      this.#renderNote();
    }
  }
}

customElements.define('gale-forges', GaleForges);
