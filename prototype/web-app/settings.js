// PROTOTYPE: throwaway, never merged. Answers "Where and how does the Operator edit settings in the web app?"
// (codymikol/gale#27). Three variants built on L (ledger + dim dark), switchable with ?variant=M|N|O:
//   M  One Settings panel. A header button opens #settings=<tab>: tabbed forms with Save. A Consumer's settings
//      sit in its own panel, also as forms.
//   N  Settings where they apply, with no settings place. The Capacity sentence opens #capacity, a GitHub status
//      opens #github, a Secrets link opens a #secrets matrix, browser prefs sit in a header popover, and retention
//      is a footnote under the list. Fields save as soon as they change.
//   O  A ledger of sentences. The wordmark opens #gale, and every setting is a sentence with "Change" that is
//      edited in place. A Consumer's panel reads the same way.
// Settings state is in memory, and the per-browser prefs are simulated (no real Notification prompt).
import { store, consumer, isLive, conditions, capacity, fmtAgo, dispatch } from './store.js';
import { sheet } from './refined.js';

const S = store.state;
const now = () => Date.now();
let V = null; // the mounted settings variant: 'M' | 'N' | 'O', or null for A–L

// ---------- simulated settings state ----------
S.settings = { overheadGiB: 1, prepareGiB: 2, holdMin: 10, retentionDays: 30 };
S.cred = {
  kind: 'app', checked: now() - 120e3, refreshed: null,
  token: { kind: 'command', cmd: 'gh auth token' },
  app: { id: '482113', key: { kind: 'command', cmd: 'op read "op://gale/github-app/private key"' } },
  installs: [{ owner: 'acme', left: 4630 }, { owner: 'cmikol', left: 4988 }],
};
function sec(name, scope, kind, cmd = null) {
  const s = { name, scope, kind, cmd, setAt: now() - 3 * 86400e3, error: null };
  s.error = failing(s);
  return s;
}
function failing(s) {
  if (s.kind !== 'command') return null;
  if (/ml-team/.test(s.cmd)) return 'exited 1: “ml-team” isn’t a vault in this account';
  if (/fail/.test(s.cmd)) return 'exited 1';
  return null;
}
S.secrets = [
  sec('GH_TOKEN', '*', 'command', 'gh auth token'),
  sec('ANTHROPIC_API_KEY', '*', 'command', 'op read op://gale/anthropic/key'),
  sec('ANTHROPIC_API_KEY', 'ml', 'command', 'op read op://ml-team/anthropic/key'),
  sec('GH_TOKEN', 'dotfiles', 'value'),
  sec('OPENAI_API_KEY', 'web', 'value'),
];
const B = { perm: 'default', problems: true, endings: true }; // per-browser (localStorage in the real thing)

// ---------- derived ----------
const esc = (s) => String(s ?? '').replace(/[&<>"]/g, (ch) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' }[ch]));
const cap1 = (s) => s[0].toUpperCase() + s.slice(1);
const owner = (c) => c.repo.split('/')[0];
const inst = (o) => (S.cred.kind === 'app' ? S.cred.installs.find((i) => i.owner === o) : null);
const own = (c, n) => S.secrets.find((s) => s.scope === c.name && s.name === n);
const wide = (n) => S.secrets.find((s) => s.scope === '*' && s.name === n);
const eff = (c, n) => own(c, n) ?? wide(n);
const covered = (o) => S.consumers.filter((c) => owner(c) === o).length;
const measured = () => S.host.memoryGiB - S.host.reserveGiB;
const names = () => [...new Set(S.secrets.map((s) => s.name))];
const live = (c) => S.runs.filter((r) => isLive(r) && r.consumer === c.name).length;
const and = (xs) => (xs.length < 2 ? xs.join('') : `${xs.slice(0, -1).join(', ')} and ${xs.at(-1)}`);
const getMode = () => { try { return localStorage.getItem('gale-prototype-mode') ?? 'system'; } catch { return 'system'; } };
function forge(c) {
  if (own(c, 'GH_TOKEN')) return { k: 'own', text: 'its own GH_TOKEN Secret' };
  const i = inst(owner(c));
  if (i) return { k: 'app', text: `the App’s ${i.owner} installation` };
  return { k: 'gale', text: 'the gale-wide GH_TOKEN Secret' };
}
const src = (s) => (s.kind === 'command' ? `<code>${esc(s.cmd)}</code>` : `a Value set ${fmtAgo(s.setAt)} ago`);
const status = (s) => (s.error ? `<span class="err"><span class="dot bad"></span>${esc(s.error)}</span>` : '<span class="dot ok"></span>Resolved');

// Conditions follow from the settings: Unreachable from the credential, Secrets unavailable from the Secrets.
function recompute() {
  for (const c of S.consumers) {
    c.unreachable = S.cred.kind === 'app' && !inst(owner(c));
    const need = ['ANTHROPIC_API_KEY', ...(forge(c).k === 'app' ? [] : ['GH_TOKEN'])];
    const bad = need.map((n) => [n, eff(c, n)]).find(([, s]) => !s || s.error);
    c.secretsUnavailable = bad ? `${bad[0]}: ${bad[1] ? bad[1].error : 'no entry here or gale-wide'}` : null;
  }
}
recompute();
const emit = () => { recompute(); store.dispatchEvent(new Event('change')); store.dispatchEvent(new Event('settings')); };

function setField(k, v, ds = {}) {
  const n = v === '' ? null : Number(v);
  if (k === 'capacity') S.host.operatorFigure = n;
  else if (k === 'cap') consumer(ds.consumer).cap = n ?? Infinity;
  else if (k === 'overheadGiB') {
    const to = n ?? 1;
    S.consumers.forEach((c) => (c.footprint += to - S.settings.overheadGiB));
    S.settings.overheadGiB = to;
  } else if (n != null) S.settings[k] = n;
}

// ---------- actions (buttons) and submits (forms) ----------
const findSec = (d) => S.secrets.find((s) => s.scope === d.scope && s.name === d.name);
const A = {
  secretTest(d) { const s = findSec(d); s.error = failing(s); },
  secretDelete(d, me) { S.secrets = S.secrets.filter((x) => x !== findSec(d)); me.ui.edit = ''; },
  credTest() { S.cred.checked = now(); },
  credRefresh() { S.cred.checked = now(); S.cred.refreshed = now(); },
  notifAllow() { B.perm = 'granted'; },
  notifToggle(d) { B[d.k] = !B[d.k]; },
  mode(d) {
    try { localStorage.setItem('gale-prototype-mode', d.v); } catch {}
    document.querySelector('#app > *')?.applyMode?.();
  },
  pause(d) { dispatch('pause', d); },
  resume(d) { dispatch('resume', d); },
  remove(d, me) {
    const c = consumer(d.consumer);
    const n = live(c);
    if (n) { me.ui.err = `${c.name} has ${n} live ${n === 1 ? 'Run' : 'Runs'}. Stop or cancel ${n === 1 ? 'it' : 'them'}, or wait for ${n === 1 ? 'it' : 'them'} to settle, then remove it.`; return; }
    if (me.ui.confirm !== c.name) { me.ui.confirm = c.name; return; }
    S.consumers = S.consumers.filter((x) => x !== c);
    S.queue = S.queue.filter((i) => i.consumer !== c.name);
    S.secrets = S.secrets.filter((s) => s.scope !== c.name);
    location.hash = '';
  },
};
const F = {
  secret(f, d, me) {
    const scope = f.dataset.scope;
    const name = (f.dataset.orig || d.name || '').trim();
    let s = S.secrets.find((x) => x.scope === scope && x.name === name);
    if (!s && d.kind === 'value' && !d.value) { me.ui.err = 'Type the value.'; return false; }
    if (!s) { s = sec(name, scope, d.kind); S.secrets.push(s); }
    s.kind = d.kind;
    if (d.kind === 'command') s.cmd = d.cmd; else { s.cmd = null; if (d.value) s.setAt = now(); }
    s.error = failing(s);
  },
  settings(f, d) { for (const [k, v] of Object.entries(d)) setField(k, v, f.dataset); },
  cred(f, d) {
    const c = S.cred;
    c.kind = d.kind;
    if (d.kind === 'token') c.token = { kind: d.tkind, cmd: d.tkind === 'command' ? d.tcmd : null, setAt: d.tvalue ? now() : c.token.setAt };
    else { c.app.id = d.appId; c.app.key = { kind: d.kkind, cmd: d.kkind === 'command' ? d.kcmd : null, setAt: d.kvalue ? now() : c.app.key.setAt }; }
    c.checked = now();
  },
};

// ---------- styles ----------
const CSS = `
  :host { display: block; min-height: 0; overflow: auto; scrollbar-width: thin; scrollbar-color: var(--line) transparent; }
  :host(s-retention-n), :host(s-browser-n) { overflow: visible; }
  .sp { padding: 26px 30px 90px; font-size: 14px; }
  .sp > .num { color: var(--muted); font-size: 14px; }
  .sp h2 { font: 700 26px/1.15 var(--display); letter-spacing: -.025em; margin: 4px 0 14px; }
  .sp h3 { font: 600 12.5px var(--font); color: var(--muted); margin: 30px 0 10px; letter-spacing: .03em; text-transform: uppercase; }
  .tabs { display: flex; gap: 22px; border-bottom: 1px solid var(--line); margin: 0 0 22px; }
  .tabs button { background: none; border: 0; border-radius: 0; padding: 6px 0 9px; color: var(--muted); border-bottom: 2px solid transparent; font-size: 14px; }
  .tabs button.on { color: var(--ink); border-color: var(--ink); font-weight: 500; }
  .field { display: grid; gap: 6px; margin: 0 0 18px; }
  .hint, .unit { color: var(--muted); font-size: 12.5px; }
  input, textarea { font: inherit; padding: 7px 10px; border: 1px solid var(--line); border-radius: 8px; background: var(--bg); color: var(--ink); }
  input[type=number] { width: 110px; } input.inline { width: 64px; padding: 2px 6px; margin: 0 2px; }
  .mono, code { font: 12.5px var(--mono); } code { background: var(--sel); padding: 1px 5px; border-radius: 5px; overflow-wrap: anywhere; }
  .seg { display: inline-flex; width: max-content; border: 1px solid var(--line); border-radius: 8px; padding: 2px; gap: 2px; }
  .seg label { display: block; margin: 0; padding: 4px 10px; border-radius: 6px; color: var(--muted); cursor: pointer; font-size: 13px; }
  .seg input { display: none; } .seg label:has(input:checked) { background: var(--sel); color: var(--ink); }
  button { font: inherit; cursor: pointer; background: var(--surface); border: 1px solid var(--line); border-radius: 8px; padding: 5px 12px; font-size: 13px; color: var(--ink); }
  button:hover { border-color: var(--ink); }
  button.primary { background: var(--ink); color: var(--on-ink); border-color: var(--ink); }
  button[disabled] { opacity: .35; cursor: default; }
  .danger { color: var(--attention) !important; } button.danger.solid { background: var(--attention); color: var(--on-ink) !important; border-color: var(--attention); }
  .link { background: none; border: 0; padding: 0; font: inherit; color: var(--ink); text-decoration: underline; text-decoration-color: var(--muted); text-underline-offset: 3px; cursor: pointer; }
  .link:hover { text-decoration-color: var(--ink); }
  .row2 { display: flex; gap: 8px; align-items: center; flex-wrap: wrap; }
  .row2.end { align-items: end; } .row2.end .field { margin: 0; }
  table { border-collapse: collapse; width: 100%; font-size: 13.5px; }
  th { text-align: left; font-weight: 500; color: var(--muted); font-size: 12.5px; padding: 6px 12px 6px 0; border-bottom: 1px solid var(--line); }
  td { padding: 9px 12px 9px 0; border-bottom: 1px solid var(--line); vertical-align: top; }
  td:last-child { text-align: right; padding-right: 0; }
  .dim { color: var(--muted); }
  .dot { display: inline-block; width: 8px; height: 8px; border-radius: 50%; background: var(--c); margin-right: 7px; vertical-align: 1px; }
  .dot.ok { --c: var(--queued); } .dot.bad { --c: var(--attention); } .dot.warn { --c: var(--waiting); } .dot.off { --c: var(--done); }
  .err { color: var(--attention); }
  .note { color: var(--muted); font-size: 13px; margin: 8px 0 14px; }
  .saved { color: var(--queued); font-size: 12.5px; }
  p { line-height: 1.55; margin: 0 0 12px; }
  .box { border: 1px solid var(--line); border-radius: 10px; padding: 16px 18px 14px; margin: 6px 0 12px; background: var(--surface); }
  ul.plain { list-style: none; padding: 0; margin: 0; } ul.plain li { padding: 6px 0; border-bottom: 1px solid var(--line); }
  .check { display: grid; grid-template-columns: auto 1fr; gap: 0 8px; margin: 6px 0; cursor: pointer; }
  .check .hint { grid-column: 2; }
  dl.facts { display: grid; grid-template-columns: max-content 1fr; gap: 8px 22px; margin: 16px 0 0; font-size: 13.5px; }
  dl.facts dt { color: var(--muted); } dl.facts dd { margin: 0; }
  .cond-list { margin: 8px 0 12px; padding-left: 18px; color: var(--attention); }
  /* N: the Secrets matrix */
  .matrix th.on, .matrix td.on { background: var(--sel); }
  .matrix td { text-align: left !important; padding: 6px 8px 6px 0; } .matrix th { padding-right: 8px; }
  .matrix th:first-child, .matrix td:first-child { padding-left: 6px; }
  .cell { width: 100%; text-align: left; white-space: nowrap; padding: 4px 8px; }
  .cell.inh { background: none; border-style: dashed; color: var(--muted); }
  .cell.sel { border-color: var(--ink); }
  /* O: the ledger */
  .prose .sent { font-size: 15px; line-height: 1.65; margin: 0 0 12px; max-width: 62ch; }
  .prose .sent b { font-weight: 600; }
  .prose .sent .link.act { color: var(--muted); font-size: 13.5px; }
  .prose form.box { max-width: 62ch; }
  /* fields shown by kind */
  form:has([name=kind][value=app]:checked) .when-token, form:has([name=kind][value=token]:checked) .when-app { display: none; }
  ${['', 'k', 't'].map((p) => `form:has([name=${p}kind][value=value]:checked) .when-${p}command, form:has([name=${p}kind][value=command]:checked) .when-${p}value { display: none; }`).join('\n  ')}
  /* N: the footnote and popover */
  .foot { margin: 40px 40px 0; color: var(--muted); font-size: 13px; }
  .pop { padding: 16px 18px 6px; } .pop .field { margin-bottom: 14px; }
`;
const xs = new CSSStyleSheet(); xs.replaceSync(CSS);
const APPX = `
  .header { position: relative; grid-template-columns: auto 1fr !important; grid-auto-flow: column; }
  .hbtn { background: none; border: 1px solid var(--line); border-radius: 8px; padding: 7px 12px; color: var(--ink); font: inherit; font-size: 13px; cursor: pointer; }
  .hbtn:hover { border-color: var(--ink); }
  .hlink { color: var(--muted); font-size: 13.5px; cursor: pointer; white-space: nowrap; }
  .hlink:hover { color: var(--ink); }
  .hlink .dot { display: inline-block; width: 7px; height: 7px; border-radius: 50%; margin-right: 6px; vertical-align: 1px; background: var(--queued); }
  .hlink .dot.bad { background: var(--attention); }
  r-capacity.click, .wordmark.click { cursor: pointer; }
  r-capacity.click:hover, .wordmark.click:hover { text-decoration: underline; text-decoration-color: var(--line); text-underline-offset: 4px; }
  s-browser-n { position: absolute; right: 40px; top: calc(100% - 6px); z-index: 20; width: 340px; background: var(--surface);
    border: 1px solid var(--line); border-radius: 12px; box-shadow: 0 16px 40px -8px var(--shadow); }
  s-browser-n[hidden] { display: none; }
`;
const appx = new CSSStyleSheet(); appx.replaceSync(APPX);

// ---------- base element ----------
class SB extends HTMLElement {
  ui = {};
  connectedCallback() {
    if (!this.shadowRoot) {
      const r = this.attachShadow({ mode: 'open' });
      r.adoptedStyleSheets = [sheet('H'), xs];
      r.addEventListener('click', (e) => {
        const a = e.target.closest('[data-s]');
        if (a) { e.preventDefault(); this.do(a.dataset.s, { ...a.dataset }); return; }
        const o = e.target.closest('[data-open]');
        if (o) { e.preventDefault(); location.hash = o.dataset.open; }
      });
      r.addEventListener('submit', (e) => {
        e.preventDefault();
        const f = e.target;
        this.ui.err = '';
        if (F[f.dataset.f](f, Object.fromEntries(new FormData(f)), this) === false) return this.render();
        this.ui.edit = ''; this.ui.saved = f.dataset.f; emit(); this.clearSaved();
      });
      r.addEventListener('input', (e) => e.target.form?.querySelector('.save')?.removeAttribute('disabled'));
      r.addEventListener('change', (e) => { // N: fields marked data-auto save as they change
        const t = e.target;
        if (t.dataset.auto == null) return;
        setField(t.name, t.value, t.dataset); this.ui.saved = t.name; emit(); this.clearSaved();
      });
    }
    this._r = () => this.render();
    store.addEventListener('settings', this._r);
    this.render();
  }
  disconnectedCallback() { store.removeEventListener('settings', this._r); }
  clearSaved() { clearTimeout(this._t); this._t = setTimeout(() => { this.ui.saved = ''; this.render(); }, 1800); }
  saved(k) { return this.ui.saved === k ? '<span class="saved">Saved</span>' : ''; }
  do(name, d) {
    if (name === 'ui') { this.ui[d.k] = d.v ?? ''; this.ui.err = ''; if (d.k === 'edit') this.ui.confirm = ''; return this.render(); }
    this.ui.err = '';
    A[name](d, this);
    emit();
  }
  html(s) { this.shadowRoot.innerHTML = s; }
}
const def = (n, c) => customElements.get(n) || customElements.define(n, c);

// ---------- shared pieces ----------
const radio = (n, v, l, cur) => `<label><input type="radio" name="${n}" value="${v}" ${cur === v ? 'checked' : ''}>${l}</label>`;
function secretFields(p, s, label) {
  return `<div class="field">${label}<span class="seg">${radio(p + 'kind', 'command', 'Command', s.kind)}${radio(p + 'kind', 'value', 'Value', s.kind)}</span></div>
    <label class="field when-${p}command"><input name="${p}cmd" class="mono" value="${esc(s.cmd ?? '')}" placeholder="op read op://vault/item/field">
      <span class="hint">gale runs this once, keeps the output in memory, and runs it again when you edit, test or refresh it.</span></label>
    <label class="field when-${p}value"><input name="${p}value" type="password" autocomplete="off" placeholder="${s.kind === 'value' && s.setAt ? `Set ${fmtAgo(s.setAt)} ago. Type to replace it.` : 'Paste it here'}">
      <span class="hint">Write-only. gale keeps it in a 0600 file under ~/.gale/secrets/ and never shows it again.</span></label>`;
}
// s: an existing entry, a {name, fresh} override of a known name, or null for a new name.
function secretForm(s, scope, me) {
  const isNew = !s || s.fresh;
  return `<form data-f="secret" data-scope="${scope}" data-orig="${esc(s?.name ?? '')}" class="box">
    ${s ? `<div class="field"><b class="mono">${esc(s.name)}</b>${s.fresh ? `<span class="hint">${scope === '*' ? 'gale-wide' : `Only for ${scope}. Overrides the gale-wide entry.`}</span>` : ''}</div>`
      : `<label class="field">Name<input name="name" class="mono" required placeholder="ANTHROPIC_API_KEY" pattern="[A-Z_][A-Z0-9_]*"></label>`}
    ${secretFields('', s && !s.fresh ? s : { kind: 'command' }, 'Kind')}
    ${me.ui.err ? `<p class="err">${me.ui.err}</p>` : ''}
    <div class="row2"><button class="primary">${isNew ? 'Add' : 'Save'}</button>
      ${!isNew ? `<button type="button" data-s="secretTest" data-name="${esc(s.name)}" data-scope="${scope}">Test</button>
      <button type="button" class="danger" data-s="secretDelete" data-name="${esc(s.name)}" data-scope="${scope}">Delete</button>` : ''}
      <button type="button" data-s="ui" data-k="edit" data-v="">Cancel</button></div>
  </form>`;
}
function credForm(me, cancel = false) {
  const c = S.cred;
  return `<form data-f="cred">
    <div class="field">Kind<span class="seg">${radio('kind', 'app', 'GitHub App (recommended)', c.kind)}${radio('kind', 'token', 'Token', c.kind)}</span></div>
    <div class="when-app">
      <label class="field">App ID<input name="appId" value="${esc(c.app.id)}" inputmode="numeric" style="width:160px"></label>
      ${secretFields('k', c.app.key, 'Private key')}
    </div>
    <div class="when-token">${secretFields('t', c.token, 'Token')}
      <p class="note">A personal token, or <code>gh auth token</code>. Polling and every Run share its 5,000 requests an hour.</p></div>
    <p class="note"><span class="dot ok"></span>Working. Checked ${fmtAgo(c.checked)} ago${c.refreshed ? `, and found ${c.installs.length} installations` : ''}. ${me.saved('cred')}</p>
    <div class="row2"><button class="primary save" ${cancel ? '' : 'disabled'}>Save changes</button>
      <button type="button" data-s="credTest">Test</button>
      ${c.kind === 'app' ? '<button type="button" data-s="credRefresh">Refresh installations</button>' : ''}
      ${cancel ? '<button type="button" data-s="ui" data-k="edit" data-v="">Cancel</button>' : ''}</div>
  </form>`;
}
function installTable() {
  const c = S.cred;
  if (c.kind !== 'app') return '<p class="note">With a Token there are no installations: polling and every Run share one rate-limit bucket.</p>';
  const unc = [...new Set(S.consumers.map(owner))].filter((o) => !inst(o));
  return `<table><tr><th>Installed for</th><th>Consumers</th><th>Requests left this hour</th></tr>
    ${c.installs.map((i) => `<tr><td>${i.owner}</td><td class="tnum">${covered(i.owner)}</td><td class="tnum">${i.left.toLocaleString()} of 5,000</td></tr>`).join('')}
    ${unc.map((o) => `<tr><td class="err">${o}</td><td class="tnum">${covered(o)}</td><td class="err">Not installed, so ${and(S.consumers.filter((x) => owner(x) === o).map((x) => x.name))} can’t be polled</td></tr>`).join('')}</table>`;
}
function forgeTable() {
  return `<table><tr><th>Consumer</th><th>Runs and fetches use</th></tr>
    ${S.consumers.map((c) => `<tr><td><a class="link" data-open="consumer=${c.name}">${c.name}</a></td><td>${cap1(forge(c).text)}</td></tr>`).join('')}</table>`;
}
const KNOB = {
  capacity: ['Capacity of Host local', 'GiB', () => `Leave it empty to use what podman reports (${S.host.memoryGiB} GiB) minus 512 MiB: ${measured()} GiB.`, 'step="0.5" min="1"'],
  overheadGiB: ['Added to every Run’s Footprint', 'GiB', () => 'For the launcher and its two Connector sandboxes. Default 1.', 'step="0.25" min="0"'],
  prepareGiB: ['Held while a Prepare runs', 'GiB', () => 'Only one Prepare runs at a time. Default 2.', 'step="0.5" min="0"'],
  holdMin: ['Hold Capacity for the front candidate after', 'minutes', () => 'gale stops launching past a candidate that has waited this long. Default 10.', 'min="0"'],
  retentionDays: ['Delete an ended Run’s logs after', 'days', () => 'Each Consumer’s newest 20 are always kept. Run history and Actions are kept forever.', 'min="1"'],
};
const kval = (k) => (k === 'capacity' ? S.host.operatorFigure ?? '' : S.settings[k]);
function knob(k, me, auto = false) {
  const [label, unit, hint, attrs] = KNOB[k];
  return `<label class="field">${label}<span class="row2"><input name="${k}" type="number" ${attrs} value="${kval(k)}" ${k === 'capacity' ? `placeholder="${measured()}"` : ''} ${auto ? 'data-auto' : ''}>
    <span class="unit">${unit}</span>${me.saved(k)}</span><span class="hint">${hint()}</span></label>`;
}
function browserPrefs() {
  const mode = getMode();
  const notif = B.perm === 'default'
    ? '<p class="dim" style="margin:0">Off. While a tab is open, gale can tell you about problems and Runs that end.</p><div><button data-s="notifAllow">Turn on notifications</button></div>'
    : `<label class="check"><input type="checkbox" data-s="notifToggle" data-k="problems" ${B.problems ? 'checked' : ''}>Problems<span class="hint">when something needs you</span></label>
       <label class="check"><input type="checkbox" data-s="notifToggle" data-k="endings" ${B.endings ? 'checked' : ''}>Run endings<span class="hint">quietly, and not for Declined Runs or ones you ended</span></label>`;
  return `<div class="field">Appearance<span class="seg">${['light', 'dark', 'system'].map((m) => `<label><input type="radio" name="mode" data-s="mode" data-v="${m}" ${mode === m ? 'checked' : ''}>${cap1(m)}</label>`).join('')}</span></div>
    <div class="field">Notifications${notif}</div>
    <p class="note">Only this browser keeps these. gale doesn’t store them.</p>`;
}
function overview(c) {
  const conds = conditions(c);
  return `<div class="num">${c.repo}</div><h2>${c.name}</h2>
    ${conds.length ? `<ul class="cond-list">${conds.map((k) => `<li>${k.label}: ${esc(k.why)}</li>`).join('')}</ul>` : ''}
    <div class="row2">${c.paused || c.unhealthy ? `<button data-s="resume" data-consumer="${c.name}">Resume</button>` : `<button data-s="pause" data-consumer="${c.name}">Pause</button>`}</div>`;
}
const capv = (c) => (c.cap === Infinity ? '' : c.cap);
function removeBlock(c, me, prose = false) {
  const lead = prose
    ? `<p class="sent"><button class="link danger" data-s="remove" data-consumer="${c.name}">Remove ${c.name}</button>. This deletes its Clone and keeps its history.</p>`
    : `<p>Removing ${c.name} deletes its Clone at <code>~/.gale/repos/${c.name}</code>. Its Runs and Actions stay in history.</p>`;
  if (me.ui.confirm === c.name) {
    return `${prose ? '' : lead}<div class="row2"><button class="danger solid" data-s="remove" data-consumer="${c.name}">Remove ${c.name} now</button>
      <button data-s="ui" data-k="confirm" data-v="">Keep it</button></div>`;
  }
  return `${lead}${me.ui.err ? `<p class="err">${me.ui.err}</p>` : ''}${prose ? '' : `<button class="danger" data-s="remove" data-consumer="${c.name}">Remove ${c.name}…</button>`}`;
}
// The Secrets one Consumer sees: its own entries, then what it inherits.
function consumerSecretNames(c) {
  return [...new Set(['GH_TOKEN', 'ANTHROPIC_API_KEY', ...S.secrets.filter((s) => s.scope === '*' || s.scope === c.name).map((s) => s.name)])];
}

// ================= M: one Settings panel, tabbed forms =================
const TABS = [['github', 'GitHub'], ['secrets', 'Secrets'], ['capacity', 'Capacity'], ['history', 'History'], ['browser', 'This browser']];
const M = {
  github: (me) => `${credForm(me)}<h3>Installations</h3>${installTable()}<h3>Credential each Consumer uses</h3>${forgeTable()}`,
  secrets(me) {
    const rows = S.secrets.filter((s) => s.scope === '*');
    const mine = S.consumers.filter((c) => S.secrets.some((s) => s.scope === c.name));
    return `<p>A gale-wide Secret goes to every Consumer that has no entry of its own with that name.</p>
      <table><tr><th>Name</th><th>From</th><th>Status</th><th></th></tr>
      ${rows.map((s) => (me.ui.edit === `*:${s.name}` ? `<tr><td colspan="4">${secretForm(s, '*', me)}</td></tr>`
        : `<tr><td class="mono">${s.name}</td><td>${src(s)}</td><td>${status(s)}</td><td><button data-s="ui" data-k="edit" data-v="*:${s.name}">Edit</button></td></tr>`)).join('')}</table>
      <div style="margin-top:12px">${me.ui.edit === 'new' ? secretForm(null, '*', me) : '<button data-s="ui" data-k="edit" data-v="new">Add a gale-wide Secret</button>'}</div>
      <h3>Consumers with their own entries</h3>
      <ul class="plain">${mine.map((c) => `<li><a class="link" data-open="consumer=${c.name}">${c.name}</a>: ${S.secrets.filter((s) => s.scope === c.name).map((s) => `<span class="mono">${s.name}</span>${s.error ? ' <span class="dot bad"></span>' : ''}`).join(', ')}</li>`).join('')}</ul>`;
  },
  capacity: (me) => `<form data-f="settings">${knob('capacity', me)}${knob('overheadGiB', me)}${knob('prepareGiB', me)}${knob('holdMin', me)}
    <div class="row2"><button class="primary save" disabled>Save changes</button>${me.saved('settings')}</div></form>`,
  history: (me) => `<form data-f="settings">${knob('retentionDays', me)}<div class="row2"><button class="primary save" disabled>Save changes</button>${me.saved('settings')}</div></form>`,
  browser: () => browserPrefs(),
};
def('s-settings-m', class extends SB {
  render() {
    const tab = (location.hash.match(/settings=(\w+)/) ?? [])[1] ?? 'github';
    this.html(`<div class="sp"><h2>Settings</h2>
      <nav class="tabs">${TABS.map(([k, l]) => `<button data-open="settings=${k}" class="${k === tab ? 'on' : ''}">${l}</button>`).join('')}</nav>
      ${(M[tab] ?? M.github)(this)}</div>`);
  }
});
function consumerSecretTable(c, me) {
  return `<table><tr><th>Name</th><th>From</th><th>Status</th><th></th></tr>
    ${consumerSecretNames(c).map((n) => {
      const o = own(c, n); const w = wide(n);
      const key = `${c.name}:${n}`;
      if (me.ui.edit === key) return `<tr><td colspan="4">${secretForm(o ?? { name: n, fresh: true }, c.name, me)}</td></tr>`;
      if (o) return `<tr><td class="mono">${n}</td><td>Its own: ${src(o)}</td><td>${status(o)}</td><td><button data-s="ui" data-k="edit" data-v="${key}">Edit</button></td></tr>`;
      const unused = n === 'GH_TOKEN' && forge(c).k === 'app';
      return `<tr class="dim"><td class="mono">${n}</td><td>${w ? `gale-wide: ${src(w)}` : '<span class="err">Missing</span>'}</td>
        <td>${unused ? 'Not used: the App serves it' : w ? status(w) : ''}</td><td><button data-s="ui" data-k="edit" data-v="${key}">Override</button></td></tr>`;
    }).join('')}</table>
    <div style="margin-top:12px">${me.ui.edit === 'new' ? secretForm(null, c.name, me) : `<button data-s="ui" data-k="edit" data-v="new">Add a Secret for ${c.name}</button>`}</div>`;
}
def('s-consumer-m', class extends SB {
  render() {
    const c = consumer(this.getAttribute('consumer'));
    if (!c) return this.html('<div class="sp"><p>This Consumer was removed.</p></div>');
    this.html(`<div class="sp">${overview(c)}
      <dl class="facts"><dt>Prepared</dt><dd>${c.prepared?.rev ?? 'none'}</dd><dt>Tip</dt><dd>${c.tip}</dd>
        <dt>Runs</dt><dd class="tnum">${live(c)} live</dd><dt>Footprint</dt><dd>${c.footprint} GiB</dd></dl>
      <h3>Settings</h3>
      <form data-f="settings" data-consumer="${c.name}" class="row2 end">
        <label class="field">Most Runs at once<input name="cap" type="number" min="1" value="${capv(c)}" placeholder="No limit"></label>
        <button class="primary save" disabled>Save</button>${this.saved('settings')}</form>
      <h3>Secrets</h3>${consumerSecretTable(c, this)}
      <h3>GitHub</h3><p>Runs and fetches use ${forge(c).text}. <a class="link" data-open="settings=github">GitHub settings</a></p>
      <h3>Remove</h3>${removeBlock(c, this)}</div>`);
  }
});

// ================= N: settings where they apply, autosave =================
def('s-capacity-n', class extends SB {
  render() {
    this.html(`<div class="sp"><div class="num">Host local · podman</div><h2>Capacity</h2><r-capacity></r-capacity>
      <p class="note">(The candidates in walk order, with their verdicts, sit here too.)</p>
      <h3>This Host</h3>${knob('capacity', this, true)}
      <h3>How gale counts</h3>${knob('overheadGiB', this, true)}${knob('prepareGiB', this, true)}${knob('holdMin', this, true)}
      <p class="note">Changes save as you make them and apply on the next admission pass.</p></div>`);
  }
});
def('s-github-n', class extends SB {
  render() {
    this.html(`<div class="sp"><div class="num">The gale credential</div><h2>GitHub</h2>${credForm(this)}
      <h3>Installations</h3>${installTable()}<h3>Credential each Consumer uses</h3>${forgeTable()}</div>`);
  }
});
def('s-secrets-n', class extends SB {
  render() {
    const focus = (location.hash.match(/consumer=([^&]+)/) ?? [])[1];
    const cols = [['*', 'gale-wide'], ...S.consumers.map((c) => [c.name, c.name])];
    const ns = [...new Set(['GH_TOKEN', 'ANTHROPIC_API_KEY', ...names()])];
    const cell = (n, scope) => {
      const s = S.secrets.find((x) => x.scope === scope && x.name === n);
      const key = `${scope}:${n}`;
      const sel = this.ui.edit === key ? 'sel' : '';
      if (s) return `<button class="cell ${sel}" data-s="ui" data-k="edit" data-v="${key}"><span class="dot ${s.error ? 'bad' : 'ok'}"></span>${s.kind === 'command' ? 'Command' : 'Value'}</button>`;
      if (scope === '*') return `<button class="cell inh ${sel}" data-s="ui" data-k="edit" data-v="${key}">+ Add</button>`;
      const c = consumer(scope);
      const label = n === 'GH_TOKEN' && forge(c).k === 'app' ? 'App' : wide(n) ? '↑ gale-wide' : '—';
      return `<button class="cell inh ${sel}" data-s="ui" data-k="edit" data-v="${key}" title="Override for ${scope}">${label}</button>`;
    };
    let form = '';
    if (this.ui.edit === 'new') form = secretForm(null, '*', this);
    else if (this.ui.edit) {
      const [scope, n] = this.ui.edit.split(':');
      const s = S.secrets.find((x) => x.scope === scope && x.name === n);
      form = `${s ? `<p>${status(s)}</p>` : ''}${secretForm(s ?? { name: n, fresh: true }, scope, this)}`;
    }
    this.html(`<div class="sp"><h2>Secrets</h2>
      <p>Each column is where an entry is set. A Consumer’s own entry beats the gale-wide one. Click a cell to edit or override it.</p>
      <div style="overflow-x:auto"><table class="matrix"><tr><th>Name</th>${cols.map(([k, l]) => `<th class="${k === focus ? 'on' : ''}">${l}</th>`).join('')}</tr>
        ${ns.map((n) => `<tr><td class="mono">${n}</td>${cols.map(([k]) => `<td class="${k === focus ? 'on' : ''}">${cell(n, k)}</td>`).join('')}</tr>`).join('')}</table></div>
      <div style="margin:12px 0">${this.ui.edit === 'new' ? '' : '<button data-s="ui" data-k="edit" data-v="new">Add a Secret</button>'}</div>
      ${form}</div>`);
  }
});
def('s-consumer-n', class extends SB {
  render() {
    const c = consumer(this.getAttribute('consumer'));
    if (!c) return this.html('<div class="sp"><p>This Consumer was removed.</p></div>');
    const mine = S.secrets.filter((s) => s.scope === c.name);
    this.html(`<div class="sp">${overview(c)}
      <dl class="facts"><dt>Prepared</dt><dd>${c.prepared?.rev ?? 'none'}</dd><dt>Tip</dt><dd>${c.tip}</dd>
        <dt>Most Runs at once</dt><dd><input class="inline" name="cap" type="number" min="1" value="${capv(c)}" placeholder="∞" data-auto data-consumer="${c.name}"> ${live(c)} live ${this.saved('cap')}</dd>
        <dt>Footprint</dt><dd>${c.footprint} GiB</dd>
        <dt>GitHub</dt><dd>${cap1(forge(c).text)}. <a class="link" data-open="github">GitHub</a></dd>
        <dt>Secrets</dt><dd>${mine.length ? `Its own ${and(mine.map((s) => `<span class="mono">${s.name}</span>${s.error ? ' <span class="dot bad"></span>' : ''}`))}, the rest gale-wide.` : 'All gale-wide.'}
          <a class="link" data-open="secrets&consumer=${c.name}">Secrets</a></dd></dl>
      <h3>Remove</h3>${removeBlock(c, this)}</div>`);
  }
});
def('s-browser-n', class extends SB {
  render() { this.html(`<div class="pop">${browserPrefs()}</div>`); }
});
def('s-retention-n', class extends SB {
  render() {
    this.html(`<p class="foot">gale deletes an ended Run’s logs after <input class="inline" name="retentionDays" type="number" min="1" value="${S.settings.retentionDays}" data-auto> days,
      but always keeps each Consumer’s newest 20. ${this.saved('retentionDays')}</p>`);
  }
});

// ================= O: a ledger of sentences, edited in place =================
function line(me, key, html, form, verb = 'Change') {
  if (me.ui.edit === key) return form;
  return `<p class="sent">${html} <button class="link act" data-s="ui" data-k="edit" data-v="${key}">${verb}</button></p>`;
}
const knobForm = (k, me, extra = '') => `<form data-f="settings" class="box" ${extra}>${knob(k, me)}
  <div class="row2"><button class="primary">Save</button><button type="button" data-s="ui" data-k="edit" data-v="">Cancel</button></div></form>`;
def('s-gale-o', class extends SB {
  render() {
    const c = S.cred; const st = S.settings; const app = c.kind === 'app';
    const keySrc = app ? (c.app.key.kind === 'command' ? `<code>${esc(c.app.key.cmd)}</code>` : 'a Value') : (c.token.kind === 'command' ? `<code>${esc(c.token.cmd)}</code>` : 'a Value');
    const unc = app ? [...new Set(S.consumers.map(owner))].filter((o) => !inst(o)) : [];
    const uncC = S.consumers.filter((x) => unc.includes(owner(x))).map((x) => x.name);
    const byOwn = S.consumers.filter((x) => forge(x).k === 'own').map((x) => x.name);
    const byWide = app ? S.consumers.filter((x) => forge(x).k === 'gale').map((x) => x.name) : [];
    const exc = [byOwn.length && `${and(byOwn)}, which ${byOwn.length > 1 ? 'have their' : 'has its'} own GH_TOKEN`,
      byWide.length && `${and(byWide)}, which ${byWide.length > 1 ? 'use' : 'uses'} the gale-wide GH_TOKEN`].filter(Boolean);
    const total = capacity().total;
    const mode = getMode();
    const overrides = S.consumers.filter((x) => S.secrets.some((s) => s.scope === x.name));
    this.html(`<div class="sp prose"><div class="num">${S.consumers.length} Consumers on Host local</div><h2>gale</h2>
      <h3>GitHub</h3>
      ${this.ui.edit === 'cred' ? `<div class="box">${credForm(this, true)}</div>`
        : `<p class="sent">gale reaches GitHub as ${app ? `<b>GitHub App ${esc(c.app.id)}</b>, with its private key from ${keySrc}` : `<b>a Token</b> from ${keySrc}`}.
          <span class="dim"><span class="dot ok"></span>It worked ${fmtAgo(c.checked)} ago.</span> ${this.saved('cred')}
          <button class="link act" data-s="ui" data-k="edit" data-v="cred">Change</button> · <button class="link act" data-s="credTest">Test</button>${app ? ' · <button class="link act" data-s="credRefresh">Refresh</button>' : ''}</p>`}
      ${app ? `<p class="sent">It is installed for ${and(c.installs.map((i) => `<b>${i.owner}</b> (${covered(i.owner)} Consumer${covered(i.owner) === 1 ? '' : 's'}, ${i.left.toLocaleString()} requests left this hour)`))}.
          ${unc.length ? `<span class="err">It isn’t installed for <b>${and(unc)}</b>, so ${and(uncC)} ${uncC.length > 1 ? 'are' : 'is'} Unreachable.</span>` : ''}</p>`
        : '<p class="sent">Polling and every Run share this token’s 5,000 requests an hour.</p>'}
      <p class="sent">Runs push with ${app ? 'the App' : 'the gale-wide GH_TOKEN'}${exc.length ? `, except ${exc.join(', and ')}` : ''}.</p>
      <h3>Secrets</h3>
      ${S.secrets.filter((s) => s.scope === '*').map((s) => line(this, `*:${s.name}`,
        `Every Consumer gets <b class="mono">${s.name}</b> from ${src(s)}${s.error ? ` <span class="err">, which fails: ${esc(s.error)}</span>` : ''}, unless it has its own.`,
        secretForm(s, '*', this))).join('')}
      ${overrides.length ? `<p class="sent">${and(overrides.map((x) => `<a class="link" data-open="consumer=${x.name}">${x.name}</a>`))} ${overrides.length > 1 ? 'have' : 'has'} entries of ${overrides.length > 1 ? 'their' : 'its'} own.</p>` : ''}
      ${this.ui.edit === 'new' ? secretForm(null, '*', this) : '<p class="sent"><button class="link act" data-s="ui" data-k="edit" data-v="new">Add a gale-wide Secret</button></p>'}
      <h3>Capacity</h3>
      ${line(this, 'capacity', `Runs on Host local may use <b>${total} GiB</b>${S.host.operatorFigure == null ? ', which is what podman reports minus 512 MiB' : ', a figure you set'}.`, knobForm('capacity', this))}
      ${line(this, 'overheadGiB', `Each Run counts <b>${st.overheadGiB} GiB</b> on top of its Box’s memory limit.`, knobForm('overheadGiB', this))}
      ${line(this, 'prepareGiB', `A Prepare holds <b>${st.prepareGiB} GiB</b> while it runs.`, knobForm('prepareGiB', this))}
      ${line(this, 'holdMin', `Once the front candidate has waited <b>${st.holdMin} minutes</b> for Capacity, gale stops launching past it.`, knobForm('holdMin', this))}
      <h3>History</h3>
      ${line(this, 'retentionDays', `gale deletes an ended Run’s logs after <b>${st.retentionDays} days</b>, but always keeps each Consumer’s newest 20.`, knobForm('retentionDays', this))}
      <h3>This browser</h3>
      <p class="sent">This browser shows gale in ${['light', 'dark', 'system'].map((m) => (m === mode ? `<b>${cap1(m)}</b>` : `<button class="link act" data-s="mode" data-v="${m}">${cap1(m)}</button>`)).join(' · ')}.</p>
      ${B.perm !== 'granted' ? '<p class="sent">Notifications are off. <button class="link act" data-s="notifAllow">Turn them on</button></p>'
        : `<p class="sent">It ${B.problems ? 'notifies you about <b>problems</b>' : 'doesn’t notify you about problems'} <button class="link act" data-s="notifToggle" data-k="problems">${B.problems ? 'Stop' : 'Start'}</button>
           and ${B.endings ? 'quietly about <b>Runs that end</b>' : 'not about Runs that end'} <button class="link act" data-s="notifToggle" data-k="endings">${B.endings ? 'Stop' : 'Start'}</button>.</p>`}
      <p class="note">gale doesn’t store these. Only this browser does.</p></div>`);
  }
});
def('s-consumer-o', class extends SB {
  render() {
    const c = consumer(this.getAttribute('consumer'));
    if (!c) return this.html('<div class="sp"><p>This Consumer was removed.</p></div>');
    const secs = consumerSecretNames(c).map((n) => {
      const o = own(c, n); const w = wide(n); const key = `${c.name}:${n}`;
      if (o) return line(this, key, `It has its own <b class="mono">${n}</b>, from ${src(o)}${o.error ? `. <span class="err">It fails: ${esc(o.error)}</span>` : ''}.`, secretForm(o, c.name, this));
      if (n === 'GH_TOKEN' && forge(c).k === 'app') return line(this, key, 'It doesn’t need a <b class="mono">GH_TOKEN</b>, because the App serves it.', secretForm({ name: n, fresh: true }, c.name, this), 'Override');
      return line(this, key, w ? `It gets <b class="mono">${n}</b> from gale-wide.` : `<span class="err">It has no <b class="mono">${n}</b>.</span>`, secretForm({ name: n, fresh: true }, c.name, this), 'Override');
    }).join('');
    this.html(`<div class="sp prose">${overview(c)}
      <p class="sent" style="margin-top:16px">gale cloned <b>${c.repo}</b> into <code>~/.gale/repos/${c.name}</code>, and its Runs use Prepared revision <b>${c.prepared?.rev ?? 'none'}</b>. Each Run counts <b>${c.footprint} GiB</b>.</p>
      ${line(this, 'cap', c.cap === Infinity ? 'It runs as many Runs at once as Capacity allows.' : `It runs at most <b>${c.cap}</b> ${c.cap === 1 ? 'Run' : 'Runs'} at once.`,
        `<form data-f="settings" data-consumer="${c.name}" class="box"><label class="field">Most Runs at once<input name="cap" type="number" min="1" value="${capv(c)}" placeholder="No limit"><span class="hint">Leave it empty for no limit.</span></label>
          <div class="row2"><button class="primary">Save</button><button type="button" data-s="ui" data-k="edit" data-v="">Cancel</button></div></form>`)}
      <p class="sent">Its Runs and fetches use <b>${forge(c).text}</b>.</p>
      <h3>Secrets</h3>${secs}
      ${this.ui.edit === 'new' ? secretForm(null, c.name, this) : `<p class="sent"><button class="link act" data-s="ui" data-k="edit" data-v="new">Give it another Secret</button></p>`}
      <h3>Remove</h3>${removeBlock(c, this, true)}</div>`);
  }
});

// ---------- panel routes ----------
const ROUTES = {
  M: [[/^#settings/, 's-settings-m'], [/^#consumer=/, 's-consumer-m']],
  N: [[/^#capacity/, 's-capacity-n'], [/^#github/, 's-github-n'], [/^#secrets/, 's-secrets-n', true], [/^#consumer=/, 's-consumer-n']],
  O: [[/^#gale/, 's-gale-o'], [/^#consumer=/, 's-consumer-o']],
};
const P = customElements.get('r-panel');
const orig = P.prototype.render;
P.prototype.render = function () {
  const r = V && ROUTES[V].find(([re]) => re.test(location.hash));
  if (!r) return orig.call(this);
  const cn = (location.hash.match(/consumer=([^&]+)/) ?? [])[1] ?? '';
  this.shadowRoot.innerHTML = `<aside class="panel on" style="grid-template-rows:minmax(0,1fr);${r[2] ? 'width:min(900px,66vw)' : ''}">
    <button class="close" style="z-index:3" aria-label="Close" onclick="location.hash=''">✕</button><${r[1]} consumer="${cn}"></${r[1]}></aside>`;
  this.style.display = 'contents';
};

// ---------- the apps: L plus each variant's entry points ----------
const HEAD = {
  M(root) {
    root.querySelector('.add').insertAdjacentHTML('beforebegin', '<button class="hbtn settings">Settings</button>');
    root.querySelector('.settings').onclick = () => (location.hash = 'settings=github');
    root.querySelector('.mode').remove(); // appearance moves into Settings → This browser
  },
  N(root, app) {
    const capEl = root.querySelector('r-capacity');
    capEl.classList.add('click'); capEl.title = 'Capacity and how gale counts it';
    capEl.onclick = () => (location.hash = 'capacity');
    root.querySelector('.mode').outerHTML = `<a class="hlink gh"></a><a class="hlink sx">Secrets</a>
      <button class="hbtn pref" aria-label="This browser" title="This browser">◐</button>`;
    root.querySelector('.gh').onclick = () => (location.hash = 'github');
    root.querySelector('.sx').onclick = () => (location.hash = 'secrets');
    const pop = document.createElement('s-browser-n'); pop.hidden = true;
    root.querySelector('.header').append(pop);
    root.querySelector('.pref').onclick = () => (pop.hidden = !pop.hidden);
    root.querySelector('.scroll').append(document.createElement('s-retention-n'));
    const gh = () => {
      const c = S.cred; const bad = S.consumers.some((x) => x.unreachable);
      root.querySelector('.gh').innerHTML = `<span class="dot ${bad ? 'bad' : ''}"></span>${c.kind === 'app' ? `GitHub App, ${c.installs.length} installations` : 'GitHub token'}`;
      root.querySelector('.sx').innerHTML = `${S.secrets.some((s) => s.error) ? '<span class="dot bad"></span>' : ''}Secrets`;
    };
    gh(); app._gh = gh; store.addEventListener('settings', gh);
  },
  O(root) {
    const w = root.querySelector('.wordmark');
    w.classList.add('click'); w.title = 'gale’s settings';
    w.onclick = () => (location.hash = 'gale');
  },
};
const Base = customElements.get('r-app-l');
for (const key of ['M', 'N', 'O']) {
  def(`s-app-${key.toLowerCase()}`, class extends Base {
    connectedCallback() {
      V = key;
      super.connectedCallback();
      this.shadowRoot.adoptedStyleSheets = [...this.shadowRoot.adoptedStyleSheets, appx];
      HEAD[key](this.shadowRoot, this);
    }
    disconnectedCallback() { super.disconnectedCallback(); V = null; if (this._gh) store.removeEventListener('settings', this._gh); }
  });
}
