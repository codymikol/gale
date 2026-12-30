import { GaleElement, sheet } from './base.js';
import { store } from '../store.js';
import * as secrets from '../secrets.js';

import { esc } from '../html.js';

/**
 * Settings → Secrets (R-WEB-5, R-SEC-1): the gale-wide entries with their
 * source and status, Edit, Test and Delete, and Add, then the Consumers
 * that have entries of their own. The list follows the `secrets` snapshot
 * for scope `gale`; an open form is kept while it updates. A Value field is
 * write-only: it starts empty and is never filled in.
 *
 * With attribute `consumer`, it is that Consumer panel's Secrets section
 * (R-WEB-4): each name its Runs use, with Edit for its own entries and
 * Override for inherited ones, plus Add for any other name.
 *
 * With attribute `forge="github"`, it is Settings → Forges' editor for the
 * Forge's one Secret, GH_TOKEN.
 */
class GaleSecretsSettings extends GaleElement {
  static styles = sheet(`
    p.lead { margin: 0 0 14px; }
    table { width: 100%; border-collapse: collapse; }
    th { text-align: left; font-weight: 500; color: var(--muted); font-size: 12px; padding: 0 8px 6px 0; }
    td { border-top: 1px solid var(--line); padding: 9px 8px 9px 0; vertical-align: top; }
    td.actions { text-align: right; white-space: nowrap; }
    .mono { font-family: var(--mono); font-size: 13px; word-break: break-all; }
    .status { display: inline-flex; gap: 6px; align-items: center; }
    .mark.ok { --c: var(--queued); } .mark.failed { --c: var(--attention); } .mark.untested { --c: var(--done); }
    .empty { color: var(--muted); padding: 10px 0; }
    form { border: 1px solid var(--line); border-radius: 10px; padding: 14px 16px; margin-top: 14px; display: grid; gap: 12px; }
    form h3 { margin: 0; font: 600 15px/1.2 var(--font); }
    label { display: grid; gap: 4px; }
    .kind { display: flex; gap: 14px; }
    .kind label { display: inline-flex; gap: 6px; align-items: center; }
    input[type="text"], input[type="password"] {
      font: inherit; color: var(--ink); background: var(--bg); border: 1px solid var(--line);
      border-radius: 8px; padding: 6px 10px;
    }
    input.mono { font-family: var(--mono); }
    .hint { color: var(--muted); font-size: 12px; }
    .row { display: flex; gap: 8px; align-items: center; flex-wrap: wrap; }
    .row .spacer { flex: 1; }
    .err { color: var(--attention); margin: 0; }
    button:disabled { opacity: .45; cursor: default; }
    button.danger { color: var(--attention); }
    h3.sub { font-size: 12px; text-transform: uppercase; letter-spacing: .06em; color: var(--muted); margin: 22px 0 8px; }
    .others ul { list-style: none; margin: 0; padding: 0; display: grid; gap: 6px; }
  `);

  static observedAttributes = ['consumer'];

  /** The open form: null, 'new', or an entry's name. */
  #editing = null;
  /** The name a new entry's form starts with (Override). */
  #prefill = '';
  /** The row awaiting a second click on its Delete. */
  #deleting = null;
  #confirmDelete = false;
  #error = '';
  #busy = new Set();

  /** The Consumer whose own entries these are, or null for gale-wide. */
  get consumer() {
    return this.getAttribute('consumer') || null;
  }

  /** `secrets.GITHUB` when these are the Forge's entries, else null. */
  get forge() {
    return this.getAttribute('forge') === secrets.GITHUB.forge ? secrets.GITHUB : null;
  }

  /** Whose entries these are, as the calls in secrets.js take it. */
  get #owner() {
    return this.forge ?? this.consumer;
  }

  attributeChangedCallback() {
    if (!this.isConnected) return;
    this.#editing = null;
    this.#deleting = null;
    this.render();
  }

  render() {
    let lead = 'A gale-wide Secret goes to every Consumer that has no entry of its own with that name.';
    if (this.forge) lead = 'The GitHub Forge’s GH_TOKEN goes to every Consumer that has none of its own and no GitHub App installation for its owner.';
    else if (this.consumer) {
      lead = `${esc(this.consumer)}’s own entry wins over an inherited one with the same name.`;
    }
    this.shadowRoot.innerHTML = `
      <p class="lead">${lead}</p>
      <table>
        <thead><tr><th>Name</th><th>From</th><th>Status</th><th></th></tr></thead>
        <tbody></tbody>
      </table>
      <div class="form"></div>
      ${this.#owner ? '' : '<div class="others"></div>'}`;
    this.shadowRoot.querySelector('tbody').addEventListener('click', (e) => this.#onRowClick(e));
    this.#renderRows();
    this.#renderForm();
  }

  subscribe() {
    this.listen('secrets', (snapshot) => {
      const shown = ['gale', secrets.scopeKey(secrets.GITHUB), secrets.scopeKey(this.#owner)];
      if (shown.includes(snapshot.scope)) this.#renderRows();
      else this.#renderOthers();
    });
    this.listen('consumer', (c) => {
      if (c.name === this.consumer) this.#renderRows();
    });
  }

  /** This scope's own entries. */
  #entries() {
    return store.get('secrets', secrets.scopeKey(this.#owner))?.entries ?? [];
  }

  #entry(name) {
    return this.#entries().find((e) => e.name === name) ?? null;
  }

  /** The rows: `{ name, from: own|forge|gale|unset, entry }`. */
  #rows() {
    if (this.forge) return secrets.forgeRows(this.#entries());
    if (!this.consumer) return this.#entries().map((e) => ({ name: e.name, from: 'own', entry: e }));
    const names = store.get('consumer', this.consumer)?.secret_names ?? [];
    const gale = store.get('secrets', 'gale')?.entries ?? [];
    const forge = store.get('secrets', secrets.scopeKey(secrets.GITHUB))?.entries ?? [];
    return secrets.consumerRows(names, this.#entries(), gale, forge);
  }

  #renderRows() {
    const tbody = this.shadowRoot.querySelector('tbody');
    if (!tbody) return;
    const rows = this.#rows();
    const from = (r) => {
      if (r.from === 'unset') return '<span class="hint">Not set anywhere</span>';
      const source = `<span class="${r.entry.kind === 'command' ? 'mono' : ''}">${esc(secrets.sourceText(r.entry))}</span>`;
      const where = secrets.inheritedFrom(r.from);
      return where ? `${source} <span class="hint">(${where})</span>` : source;
    };
    const status = (r) => {
      if (!r.entry) return '';
      if (r.entry.not_used) return `<span class="hint">${esc(secrets.statusText(r.entry))}</span>`;
      return `<span class="status"><span class="mark ${esc(r.entry.status)}"></span>${esc(secrets.statusText(r.entry))}</span>`;
    };
    const button = (r, act) => {
      const name = esc(r.name);
      const attrs = `type="button" data-name="${name}"`;
      if (act === 'test') return `<button ${attrs} data-act="test" ${this.#busy.has(r.name) ? 'disabled' : ''}>Test</button>`;
      if (act === 'edit') return `<button ${attrs} data-act="edit">Edit</button>`;
      if (act === 'delete') {
        const verb = r.entry.not_used ? 'Remove' : 'Delete';
        return `<button ${attrs} data-act="drop" class="danger">${this.#deleting === r.name ? `Really ${verb.toLowerCase()} ${name}?` : verb}</button>`;
      }
      return `<button ${attrs} data-act="override">${act === 'set' ? 'Set' : 'Override'}</button>`;
    };
    const actions = (r) => secrets.rowActions(r).map((act) => button(r, act)).join(' ');
    tbody.innerHTML = rows.length
      ? rows.map((r) => `
        <tr>
          <td class="mono">${esc(r.name)}</td>
          <td>${from(r)}</td>
          <td>${status(r)}</td>
          <td class="actions">${actions(r)}</td>
        </tr>`).join('')
      : `<tr><td colspan="4" class="empty">${this.consumer ? 'No Secrets yet.' : 'No gale-wide Secrets yet.'}</td></tr>`;
    // An entry deleted elsewhere closes its form.
    if (this.#editing && this.#editing !== 'new' && !this.#entry(this.#editing)) {
      this.#editing = null;
      this.#renderForm();
    }
    this.#renderOthers();
  }

  /** Settings → Secrets: the Consumers that have their own entries. */
  #renderOthers() {
    const slot = this.shadowRoot.querySelector('.others');
    if (!slot) return;
    const others = secrets.consumersWithOwn(store.all('secrets'));
    slot.innerHTML = `
      <h3 class="sub">Consumers with their own entries</h3>
      ${others.length
        ? `<ul>${others.map((o) => `<li><a href="#consumer=${encodeURIComponent(o.consumer)}">${esc(o.consumer)}</a>: <span class="mono">${o.names.map(esc).join(', ')}</span></li>`).join('')}</ul>`
        : '<p class="empty">None: every Consumer uses the gale-wide entries.</p>'}`;
  }

  async #onRowClick(e) {
    const button = e.target.closest('button[data-act]');
    if (!button) return;
    const name = button.dataset.name;
    if (button.dataset.act !== 'drop') this.#disarm();
    if (button.dataset.act === 'edit') {
      this.#open(name);
    } else if (button.dataset.act === 'override') {
      this.#open('new', name);
    } else if (button.dataset.act === 'drop') {
      if (this.#deleting !== name) {
        this.#deleting = name;
        this.#renderRows();
        return;
      }
      this.#deleting = null;
      this.#renderRows();
      try {
        await secrets.remove(name, this.#owner);
        this.#error = '';
        // Not #renderForm, which would discard what is typed in an open form.
        this.shadowRoot.querySelector('.form .err')?.remove();
      } catch (err) {
        this.#error = err.message;
        this.#renderForm();
      }
    } else if (button.dataset.act === 'test') {
      this.#busy.add(name);
      this.#renderRows();
      try {
        await secrets.test(name, this.#owner);
      } catch (err) {
        this.#error = err.message;
        this.#renderForm();
      } finally {
        this.#busy.delete(name);
        this.#renderRows();
      }
    }
  }

  /** Takes back a row's "Really …?". */
  #disarm() {
    if (this.#deleting === null) return;
    this.#deleting = null;
    this.#renderRows();
  }

  #open(editing, prefill = '') {
    this.#disarm();
    this.#editing = editing;
    this.#prefill = prefill;
    this.#confirmDelete = false;
    this.#error = '';
    this.#renderForm();
    this.shadowRoot.querySelector('form input:not([type="radio"], [readonly])')?.focus();
  }

  #renderForm() {
    const slot = this.shadowRoot.querySelector('.form');
    if (!slot) return;
    if (!this.#editing) {
      // The Forge's one row has its own Set button, so there is nothing else to add.
      if (this.forge) {
        slot.innerHTML = this.#error ? `<p class="err">${esc(this.#error)}</p>` : '';
        return;
      }
      slot.innerHTML = `
        ${this.#error ? `<p class="err">${esc(this.#error)}</p>` : ''}
        <div class="row" style="margin-top:14px"><button type="button" data-act="add">${this.consumer ? `Add a Secret for ${esc(this.consumer)}` : 'Add a gale-wide Secret'}</button></div>`;
      slot.querySelector('[data-act="add"]').addEventListener('click', () => this.#open('new'));
      return;
    }
    const entry = this.#editing === 'new' ? null : this.#entry(this.#editing);
    const kind = entry?.kind ?? 'command';
    const valueHint = entry?.kind === 'value'
      ? `Set ${secrets.ago(entry.value_set_at)}. Type a new one to replace it.`
      : 'Paste it here.';
    slot.innerHTML = `
      <form novalidate>
        ${entry
          ? `<h3 class="mono">${esc(entry.name)}</h3>`
          : `<label>Name<input type="text" name="name" class="mono" autocomplete="off" spellcheck="false" placeholder="ANTHROPIC_API_KEY" value="${esc(this.#prefill)}" ${this.forge ? 'readonly' : ''}></label>`}
        <div class="kind" role="radiogroup" aria-label="Kind">
          <label><input type="radio" name="kind" value="command" ${kind === 'command' ? 'checked' : ''}>Command</label>
          <label><input type="radio" name="kind" value="value" ${kind === 'value' ? 'checked' : ''}>Value</label>
        </div>
        <label data-kind="command">Command
          <input type="text" name="command" class="mono" autocomplete="off" spellcheck="false"
            value="${esc(entry?.command ?? '')}" placeholder="op read op://vault/item/field">
          <span class="hint">gale runs this once, keeps its output in memory, and runs it again when you edit, test or refresh it. Its output is never shown.</span>
        </label>
        <label data-kind="value">Value
          <input type="password" name="value" autocomplete="off" placeholder="${esc(valueHint)}">
          <span class="hint">Write-only. gale keeps it in a 0600 file under ~/.gale/secrets/ and never shows it again.</span>
        </label>
        ${this.#error ? `<p class="err">${esc(this.#error)}</p>` : ''}
        <div class="row">
          <button type="submit" class="primary" disabled>${entry ? 'Save changes' : 'Add'}</button>
          <button type="button" data-act="cancel">Cancel</button>
          <span class="spacer"></span>
          ${entry ? `<button type="button" class="danger" data-act="delete">${this.#confirmDelete ? `Really delete ${esc(entry.name)}?` : 'Delete'}</button>` : ''}
        </div>
      </form>`;
    const form = slot.querySelector('form');
    const update = () => {
      const k = form.elements.kind.value;
      for (const el of form.querySelectorAll('[data-kind]')) el.hidden = el.dataset.kind !== k;
      form.querySelector('[type="submit"]').disabled = !secrets.changeFor(entry, this.#draft(form));
    };
    form.addEventListener('input', update);
    form.addEventListener('change', update);
    update();
    form.addEventListener('submit', (e) => {
      e.preventDefault();
      this.#save(entry, form);
    });
    form.querySelector('[data-act="cancel"]').addEventListener('click', () => {
      this.#disarm();
      this.#editing = null;
      this.#error = '';
      this.#renderForm();
    });
    form.querySelector('[data-act="delete"]')?.addEventListener('click', () => this.#delete(entry));
  }

  #draft(form) {
    return {
      name: form.elements.name?.value,
      kind: form.elements.kind.value,
      command: form.elements.command.value,
      value: form.elements.value.value,
    };
  }

  async #save(entry, form) {
    const change = secrets.changeFor(entry, this.#draft(form));
    if (!change) return;
    this.#disarm();
    form.querySelector('[type="submit"]').disabled = true;
    try {
      await secrets.save(change, this.#owner);
      this.#editing = null;
      this.#error = '';
    } catch (err) {
      this.#error = err.message;
    }
    this.#renderForm();
  }

  async #delete(entry) {
    this.#disarm();
    if (!this.#confirmDelete) {
      this.#confirmDelete = true;
      this.shadowRoot.querySelector('[data-act="delete"]').textContent = `Really delete ${entry.name}?`;
      return;
    }
    try {
      await secrets.remove(entry.name, this.#owner);
      this.#editing = null;
      this.#error = '';
    } catch (err) {
      this.#error = err.message;
    }
    this.#renderForm();
  }
}

customElements.define('gale-secrets-settings', GaleSecretsSettings);
