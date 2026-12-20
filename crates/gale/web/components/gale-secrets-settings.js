import { GaleElement, sheet } from './base.js';
import { store } from '../store.js';
import * as secrets from '../secrets.js';

const esc = (s) => String(s ?? '').replace(/[&<>"']/g, (c) => `&#${c.charCodeAt(0)};`);

/**
 * Settings → Secrets (R-WEB-5, R-SEC-1): the gale-wide entries with their
 * source and status, Edit, Test and Delete, and Add. The list follows the
 * `secrets` snapshot for scope `gale`; an open form is kept while it updates.
 * A Value field is write-only: it starts empty and is never filled in.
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
  `);

  /** The open form: null, 'new', or an entry's name. */
  #editing = null;
  #confirmDelete = false;
  #error = '';
  #busy = new Set();

  render() {
    this.shadowRoot.innerHTML = `
      <p class="lead">A gale-wide Secret goes to every Consumer that has no entry of its own with that name.</p>
      <table>
        <thead><tr><th>Name</th><th>From</th><th>Status</th><th></th></tr></thead>
        <tbody></tbody>
      </table>
      <div class="form"></div>`;
    this.shadowRoot.querySelector('tbody').addEventListener('click', (e) => this.#onRowClick(e));
    this.#renderRows();
    this.#renderForm();
  }

  subscribe() {
    this.listen('secrets', (snapshot) => {
      if (snapshot.scope === 'gale') this.#renderRows();
    });
  }

  #entries() {
    return store.get('secrets', 'gale')?.entries ?? [];
  }

  #entry(name) {
    return this.#entries().find((e) => e.name === name) ?? null;
  }

  #renderRows() {
    const tbody = this.shadowRoot.querySelector('tbody');
    if (!tbody) return;
    const entries = this.#entries();
    tbody.innerHTML = entries.length
      ? entries.map((e) => `
        <tr>
          <td class="mono">${esc(e.name)}</td>
          <td class="${e.kind === 'command' ? 'mono' : ''}">${esc(secrets.sourceText(e))}</td>
          <td><span class="status"><span class="mark ${esc(e.status)}"></span>${esc(secrets.statusText(e))}</span></td>
          <td class="actions">
            <button type="button" data-act="test" data-name="${esc(e.name)}" ${this.#busy.has(e.name) ? 'disabled' : ''}>Test</button>
            <button type="button" data-act="edit" data-name="${esc(e.name)}">Edit</button>
          </td>
        </tr>`).join('')
      : '<tr><td colspan="4" class="empty">No gale-wide Secrets yet.</td></tr>';
    // An entry deleted elsewhere closes its form.
    if (this.#editing && this.#editing !== 'new' && !this.#entry(this.#editing)) {
      this.#editing = null;
      this.#renderForm();
    }
  }

  async #onRowClick(e) {
    const button = e.target.closest('button[data-act]');
    if (!button) return;
    const name = button.dataset.name;
    if (button.dataset.act === 'edit') {
      this.#open(name);
    } else if (button.dataset.act === 'test') {
      this.#busy.add(name);
      this.#renderRows();
      try {
        await secrets.test(name);
      } catch (err) {
        this.#error = err.message;
        this.#renderForm();
      } finally {
        this.#busy.delete(name);
        this.#renderRows();
      }
    }
  }

  #open(editing) {
    this.#editing = editing;
    this.#confirmDelete = false;
    this.#error = '';
    this.#renderForm();
    this.shadowRoot.querySelector('form input:not([type="radio"])')?.focus();
  }

  #renderForm() {
    const slot = this.shadowRoot.querySelector('.form');
    if (!slot) return;
    if (!this.#editing) {
      slot.innerHTML = `
        ${this.#error ? `<p class="err">${esc(this.#error)}</p>` : ''}
        <div class="row" style="margin-top:14px"><button type="button" data-act="add">Add a gale-wide Secret</button></div>`;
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
          : `<label>Name<input type="text" name="name" class="mono" autocomplete="off" spellcheck="false" placeholder="ANTHROPIC_API_KEY"></label>`}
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
    form.querySelector('[type="submit"]').disabled = true;
    try {
      await secrets.save(change);
      this.#editing = null;
      this.#error = '';
    } catch (err) {
      this.#error = err.message;
    }
    this.#renderForm();
  }

  async #delete(entry) {
    if (!this.#confirmDelete) {
      this.#confirmDelete = true;
      this.shadowRoot.querySelector('[data-act="delete"]').textContent = `Really delete ${entry.name}?`;
      return;
    }
    try {
      await secrets.remove(entry.name);
      this.#editing = null;
      this.#error = '';
    } catch (err) {
      this.#error = err.message;
    }
    this.#renderForm();
  }
}

customElements.define('gale-secrets-settings', GaleSecretsSettings);
