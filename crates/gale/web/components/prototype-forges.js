// PROTOTYPE — throwaway, branch prototype/forges-web only. Never merge.
//
// Question (gale#84, "How do Forges look in the web app?"): what do Add Forge
// and Settings look like with several Forges, and where do per-Forge health,
// Down and the poll interval show up?
//
// Three variants on the real app, switchable with `?variant=A|B|C` and the
// floating bar (← →). `?scenario=unused` shows GitHub with no Consumers and a
// failing credential, which must not read as a problem (ADR 0016).
//
//   A  One Settings tab per Forge, plus a "+ Add Forge" tab.
//   B  One "Forges" tab: a ledger of every Forge, a Forge's detail below it,
//      Add Forge as a modal stepper (also from Add Consumer's picker).
//   C  Forge health lives in the header as a strip; each Forge opens its own
//      `#forge=` panel; Add Forge happens inside Add Consumer.
//
// All Forge data is stubbed here. Nothing is saved.

import { GaleElement, sheet } from './base.js';
import { TAB_ELEMENTS } from './gale-settings.js';
import { PANELS } from './gale-panel.js';
import { SETTINGS_TABS } from '../routes.js';
import { esc } from '../html.js';

const params = new URLSearchParams(location.search);
export const VARIANTS = [['A', 'Tab per Forge'], ['B', 'Forges ledger'], ['C', 'Header strip + Forge panels']];
export const variant = VARIANTS.some(([k]) => k === params.get('variant')) ? params.get('variant') : 'A';
export const scenario = params.get('scenario') === 'unused' ? 'unused' : 'normal';

// ---------------------------------------------------------------- stub data

const UNUSED = scenario === 'unused';

const FORGES = [
  {
    name: 'github', kind: 'github', base: 'https://github.com',
    cred: UNUSED
      ? { kind: 'Token', from: 'Command', command: 'gh auth token', status: 'failed', reason: 'gh: not logged in' }
      : { kind: 'GitHub App', from: 'Value', status: 'ok', user: 'gale-bot[bot]', note: 'App 123456 · 2 installations' },
    secret: { name: 'GH_TOKEN', from: 'Command', command: 'gh auth token', status: UNUSED ? 'failed' : 'ok' },
    health: UNUSED ? 'unused' : 'ok', interval: 60, policy: null,
    consumers: UNUSED ? [] : ['api', 'web', 'infra'],
    lastPoll: '14 s ago',
  },
  {
    name: 'codeberg', kind: 'forgejo', base: 'https://codeberg.org',
    cred: { kind: 'Token', from: 'Value', status: 'ok', user: 'cody-gale', set: 'Set 3 days ago' },
    secret: { name: 'FORGEJO_TOKEN', from: 'Value', status: 'ok', set: 'Set 3 days ago', same: true },
    health: 'ok', interval: 380, policy: '2000 / 600 s',
    consumers: ['dotfiles', 'blog', 'tern', 'kite', 'wren', 'moss'],
    lastPoll: '2 min ago',
  },
  {
    name: 'acme', kind: 'forgejo', base: 'https://git.acme.dev',
    cred: { kind: 'Token', from: 'Command', command: 'op read op://ops/forgejo/token', status: 'ok', user: 'gale' },
    secret: { name: 'FORGEJO_TOKEN', from: 'Command', command: 'op read op://ops/forgejo/runs', status: 'ok', same: false },
    health: 'down', downSince: '12 min', downWhy: 'Every request timed out (connect to git.acme.dev:443).',
    interval: 60, policy: null, consumers: ['billing', 'ledger'],
    lastPoll: '12 min ago',
  },
  {
    name: 'home', kind: 'forgejo', base: 'https://forge.home.arpa/git',
    cred: { kind: 'Token', from: 'Value', status: 'failed', reason: '401 Unauthorized: the token was revoked or expired.', set: 'Set 41 days ago' },
    secret: { name: 'FORGEJO_TOKEN', from: 'Value', status: 'untested', same: true, set: 'Set 41 days ago' },
    health: 'failing', interval: 60, policy: null, consumers: ['nas-config'],
    lastPoll: '1 min ago',
  },
];

const HEALTH = {
  ok: { mark: 'queued', word: 'Polling' },
  unused: { mark: 'done', word: 'No Consumers' },
  failing: { mark: 'attention', word: 'Credential failing' },
  down: { mark: 'blocked', word: 'Down' },
};

const fmtInterval = (s) => (s < 120 ? `${s} s` : `${Math.floor(s / 60)} min ${s % 60 ? `${s % 60} s` : ''}`.trim());
const isProblem = (f) => f.consumers.length > 0 && (f.health === 'failing' || f.health === 'down');

function healthLine(f) {
  if (f.health === 'unused') return 'No Consumers on this Forge, so gale does not poll it.';
  if (f.health === 'down') return `Down for ${f.downSince}. ${f.downWhy} Its ${f.consumers.length} Consumers keep their last Queues; no new Runs start.`;
  if (f.health === 'failing') return `${f.cred.reason} Polling and launches have stopped for its ${f.consumers.length} Consumer${f.consumers.length === 1 ? '' : 's'}.`;
  return `Last poll ${f.lastPoll}.`;
}

function intervalLine(f) {
  if (f.health === 'unused') return '—';
  const base = `Every ${fmtInterval(f.interval)}`;
  if (f.policy) return `${base}, stretched to stay within half of its published ${f.policy}`;
  return base;
}

const intervalWarn = (f) => f.interval > 300;

const sharedStyles = `
  :host { display: block; }
  h3.sub { font-size: 12px; text-transform: uppercase; letter-spacing: .06em; color: var(--muted); margin: 22px 0 8px; }
  h3.sub:first-child { margin-top: 0; }
  .facts { display: grid; grid-template-columns: auto 1fr; gap: 6px 14px; margin: 0 0 6px; }
  .facts dt { color: var(--muted); }
  .facts dd { margin: 0; word-break: break-word; }
  .mono { font-family: var(--mono); font-size: 13px; }
  .status { display: inline-flex; gap: 6px; align-items: center; }
  .mark.ok { --c: var(--queued); } .mark.failed { --c: var(--attention); } .mark.untested { --c: var(--done); }
  .hint { color: var(--muted); font-size: 12px; }
  .warn { color: var(--cond-quiet); }
  .err { color: var(--attention); }
  .row { display: flex; gap: 8px; align-items: center; flex-wrap: wrap; }
  .alert { border: 1px solid var(--line); border-left: 3px solid var(--c, var(--attention)); border-radius: 8px; padding: 10px 12px; margin: 0 0 16px; }
  .alert.down { --c: var(--waiting); }
  .alert.failing { --c: var(--attention); }
  label.field { display: grid; gap: 4px; font-weight: 500; }
  input[type="text"], input[type="password"], input[type="url"] {
    font: inherit; color: var(--ink); background: var(--bg); border: 1px solid var(--line);
    border-radius: 8px; padding: 6px 10px;
  }
  fieldset { border: 0; padding: 0; margin: 0; display: flex; gap: 14px; }
  legend { font-weight: 500; padding: 0 0 6px; }
  fieldset label { display: inline-flex; gap: 6px; align-items: center; }
  form { display: grid; gap: 14px; }
  table { border-collapse: collapse; width: 100%; font-variant-numeric: tabular-nums; }
  th, td { text-align: left; padding: 6px 10px 6px 0; border-bottom: 1px solid var(--line); vertical-align: top; }
  th { color: var(--muted); font-weight: 500; font-size: 12px; }
  a { color: inherit; }
  .proto { font-size: 11px; color: var(--muted); border: 1px dashed var(--line); border-radius: 6px; padding: 2px 6px; }
`;

const consumerLinks = (f) => (f.consumers.length
  ? f.consumers.map((c) => `<a href="#consumer=${encodeURIComponent(c)}">${esc(c)}</a>`).join(', ')
  : '<span class="hint">None</span>');

function credBlock(f) {
  const c = f.cred;
  const src = c.from === 'Command' ? `<span class="mono">${esc(c.command)}</span>` : esc(c.set ?? 'Value');
  return `<dl class="facts">
    <dt>Kind</dt><dd>${esc(c.kind)}</dd>
    <dt>From</dt><dd>${src}</dd>
    <dt>Status</dt><dd><span class="status"><span class="mark ${c.status}"></span>${
      c.status === 'ok' ? `Works, as ${esc(c.user)}` : `Failed: ${esc(c.reason)}`}</span>
      ${c.status !== 'ok' && !f.consumers.length ? '<span class="hint"> · not a problem until a Consumer uses this Forge</span>' : ''}</dd>
    <dt></dt><dd class="row"><button type="button">Test</button><button type="button">Edit</button></dd>
  </dl>`;
}

function secretBlock(f) {
  const s = f.secret;
  const src = s.from === 'Command' ? `<span class="mono">${esc(s.command)}</span>` : esc(s.set ?? 'Value');
  return `<dl class="facts">
    <dt>Name</dt><dd class="mono">${esc(s.name)}</dd>
    <dt>From</dt><dd>${src}${s.same ? ' <span class="hint">(the same token as the gale credential)</span>' : ''}</dd>
    <dt>Status</dt><dd><span class="status"><span class="mark ${s.status}"></span>${s.status === 'ok' ? 'Works' : s.status === 'failed' ? 'Failed' : 'Not tested'}</span></dd>
    <dt></dt><dd class="row"><button type="button">Test</button><button type="button">Edit</button></dd>
  </dl>
  <p class="hint">Runs on this Forge use a Consumer's own <span class="mono">${esc(s.name)}</span>, else this one.</p>`;
}

function sharedBucket(f) {
  if (!f.secret.same || f.kind !== 'forgejo') return '';
  return `<p class="hint warn">Polling and Runs use the same token, so they share one rate-limit bucket${f.policy ? ` (${esc(f.policy)})` : ''}.</p>`;
}

function healthAlert(f) {
  if (!isProblem(f)) return '';
  return `<div class="alert ${f.health}" role="alert"><strong>${esc(HEALTH[f.health].word)}.</strong> ${esc(healthLine(f))}</div>`;
}

function pollingFacts(f) {
  return `<dl class="facts">
    <dt>Base URL</dt><dd class="mono">${esc(f.base)}</dd>
    <dt>Health</dt><dd><span class="status"><span class="mark ${HEALTH[f.health].mark}"></span>${esc(HEALTH[f.health].word)}</span> <span class="hint">${esc(isProblem(f) ? '' : healthLine(f))}</span></dd>
    <dt>Poll</dt><dd class="${intervalWarn(f) ? 'warn' : ''}">${esc(intervalLine(f))}${intervalWarn(f) ? '. Issues may take a while to start.' : ''}</dd>
    <dt>Consumers</dt><dd>${consumerLinks(f)}</dd>
  </dl>`;
}

/** The Forgejo Add Forge form, in one piece (A and C). */
function addForgeForm({ compact = false } = {}) {
  return `<form novalidate class="add-forge">
    ${compact ? '' : '<p class="muted" style="margin:0">A Forgejo instance, such as Codeberg. gale polls it with one token and gives that token to its Runs too; you can split them later.</p>'}
    <label class="field">Base URL
      <input type="url" name="base" placeholder="https://codeberg.org" autocomplete="off" spellcheck="false">
      <span class="hint">The instance's ROOT_URL, https, including any subpath.</span>
    </label>
    <label class="field">Name
      <input type="text" name="name" placeholder="codeberg" autocomplete="off" spellcheck="false" class="mono">
      <span class="hint">Short and fixed: it is how this Forge shows up in gale. <span class="mono">github</span> is taken.</span>
    </label>
    <fieldset><legend>The token comes from</legend>
      <label><input type="radio" name="from" value="command" checked>Command</label>
      <label><input type="radio" name="from" value="value">Value</label>
    </fieldset>
    <label class="field">Command
      <input type="text" name="command" class="mono" placeholder="op read op://vault/codeberg/token" autocomplete="off" spellcheck="false">
      <span class="hint">Needs issue, repository and pull-request write, plus read:organization. It fills both this Forge's gale credential and its <span class="mono">FORGEJO_TOKEN</span> Secret.</span>
    </label>
    <div class="row"><button type="submit" class="primary">Add Forge</button><span class="proto">prototype: nothing is saved</span></div>
    <div class="result" hidden>
      <h3 class="sub">Checked</h3>
      <dl class="facts">
        <dt>Instance</dt><dd><span class="status"><span class="mark ok"></span>Forgejo 13.0.2, ROOT_URL matches</span></dd>
        <dt>gale credential</dt><dd><span class="status"><span class="mark ok"></span>Works, as cody-gale</span></dd>
        <dt>FORGEJO_TOKEN</dt><dd><span class="status"><span class="mark ok"></span>Works</span></dd>
        <dt>Rate limit</dt><dd>Published: 2000 / 600 s. gale polls within half of it.</dd>
      </dl>
      <div class="row"><a href="#add"><button type="button" class="primary">Add a Consumer on this Forge</button></a></div>
    </div>
  </form>`;
}

function wireAddForge(root) {
  const form = root.querySelector('form.add-forge');
  if (!form) return;
  form.addEventListener('submit', (e) => {
    e.preventDefault();
    form.querySelector('.result').hidden = false;
  });
  const base = form.elements.base;
  base.addEventListener('input', () => {
    try {
      const host = new URL(base.value).hostname.split('.');
      const guess = host.length > 1 ? host[host.length - 2] : host[0];
      if (!form.elements.name.dataset.touched) form.elements.name.value = guess;
    } catch { /* not a URL yet */ }
  });
  form.elements.name.addEventListener('input', () => { form.elements.name.dataset.touched = '1'; });
}

/** Wraps the real GitHub tab (credential form, installations) under the GitHub Forge's health. */
function githubBody(f) {
  return `${healthAlert(f)}${pollingFacts(f)}
    <h3 class="sub">gale credential</h3>
    ${UNUSED ? credBlock(f) : '<gale-github-settings></gale-github-settings>'}
    <h3 class="sub">Forge token Secret</h3>${secretBlock(f)}`;
}

function forgejoBody(f) {
  return `${healthAlert(f)}${pollingFacts(f)}
    <h3 class="sub">gale credential</h3>${credBlock(f)}
    <h3 class="sub">Forge token Secret</h3>${secretBlock(f)}${sharedBucket(f)}
    <div class="row" style="margin-top:18px">
      <button type="button" ${f.consumers.length ? 'disabled title="Remove its Consumers first"' : ''}>Remove Forge</button>
      ${f.consumers.length ? `<span class="hint">Used by ${f.consumers.length} Consumer${f.consumers.length === 1 ? '' : 's'}; remove them first.</span>` : ''}
    </div>`;
}

const forgeBody = (f) => (f.kind === 'github' ? githubBody(f) : forgejoBody(f));

// ------------------------------------------------- shared: Secrets leftover

/** Secrets tab, with the leftover gale-wide FORGEJO_TOKEN row (ADR 0016) above the real list. */
class ProtoSecrets extends GaleElement {
  static styles = sheet(sharedStyles);
  render() {
    this.shadowRoot.innerHTML = `
      <table><thead><tr><th>Name</th><th>Source</th><th>Status</th><th></th></tr></thead><tbody>
      <tr><td class="mono">FORGEJO_TOKEN</td><td>Set 2 months ago</td>
        <td><span class="hint">Not used: a forge token lives on its Forge</span></td>
        <td style="text-align:right"><button type="button">Remove</button></td></tr></tbody></table>
      <p class="hint"><span class="proto">prototype row</span> The real gale-wide list follows.</p>
      <gale-secrets-settings></gale-secrets-settings>`;
  }
}
customElements.define('proto-secrets', ProtoSecrets);
TAB_ELEMENTS.secrets = 'proto-secrets';

// ------------------------------------------------- shared: Add Consumer

// Every variant: a Forge picker plus owner/name (gale#80). Only C adds the
// Forge inline; A and B send you to their own Add Forge.
const ADD_FORGE_HREF = { A: '#settings=add-forge' };
/** Set by B: opens Add Forge as a modal. */
let openAddForge = null;
/** The Forge the B modal just added, so the ledger selects it. */
let PROTO_ADDED = null;

customElements.define('proto-add-consumer', class extends GaleElement {
  static styles = sheet(`${sharedStyles}
    h2 { font: 700 22px/1.2 var(--display); letter-spacing: -.03em; margin: 0 0 6px; }
    .forges { display: flex; gap: 6px; flex-wrap: wrap; }
    .forges label { border: 1px solid var(--line); border-radius: 8px; padding: 5px 10px; display: inline-flex; gap: 6px; align-items: center; cursor: pointer; }
    .forges label:has(input:checked) { border-color: var(--ink); background: var(--sel); }
    .forges input { position: absolute; opacity: 0; pointer-events: none; }
    .newforge { border: 1px dashed var(--line); border-radius: 10px; padding: 14px; }
  `);
  #forge = 'github';
  render() {
    const opts = [...FORGES.map((f) => [f.name, f]), ['__new', null]];
    this.shadowRoot.innerHTML = `<h2>Add Consumer</h2>
      <p class="muted">A repo with a spindrift Consumer flake at its root, on GitHub or a Forgejo instance.</p>
      <form novalidate style="margin-top:18px">
        <div class="field" style="display:grid;gap:6px"><strong>Forge</strong><div class="forges">${opts.map(([n, f]) => `<label>
          <input type="radio" name="forge" value="${n}" ${n === this.#forge ? 'checked' : ''}>
          ${f ? `<span class="mark ${HEALTH[f.health].mark}"></span>${esc(n)}` : '+ New Forgejo instance…'}</label>`).join('')}</div>
      ${this.#forge === '__new' && variant === 'A' ? `<p class="hint" style="margin:0">Add the instance first: <a href="${ADD_FORGE_HREF[variant]}">Add Forge</a>, then come back here.</p>` : ''}</div>
        ${this.#forge === '__new' && variant === 'C' ? `<div class="newforge">${addForgeForm({ compact: true }).replace(/<form[^>]*>|<\/form>/g, '').replace('Add Forge</button>', 'Add Forge</button>')}</div>` : ''}
        <label class="field">Repo<input type="text" placeholder="owner/name, or paste its URL" autocomplete="off" spellcheck="false">
          <span class="hint">A pasted https URL picks its Forge by base URL.</span></label>
        <div class="row"><button type="submit" class="primary">Add Consumer</button></div>
      </form>`;
    for (const r of this.shadowRoot.querySelectorAll('input[name="forge"]')) {
      r.addEventListener('change', () => {
        if (r.value === '__new' && openAddForge) {
          openAddForge((name) => { this.#forge = name; this.render(); });
          this.render(); // keep the current Forge picked until the modal finishes
          return;
        }
        this.#forge = r.value;
        this.render();
      });
    }
    this.shadowRoot.querySelector('form').addEventListener('submit', (e) => e.preventDefault());
  }
});
PANELS.add = () => document.createElement('proto-add-consumer');

// ------------------------------------------------- A: one tab per Forge

function installA() {
  const i = SETTINGS_TABS.findIndex(([id]) => id === 'github');
  const forgeTabs = FORGES.map((f) => [`forge-${f.name}`,
    `${f.kind === 'github' ? 'GitHub' : f.name}${isProblem(f) ? ' •' : ''}`]);
  SETTINGS_TABS.splice(i, 1, ...forgeTabs, ['add-forge', '+ Add Forge']);
  for (const f of FORGES) {
    const tag = `proto-forge-tab-${f.name}`;
    customElements.define(tag, class extends GaleElement {
      static styles = sheet(sharedStyles);
      render() { this.shadowRoot.innerHTML = forgeBody(f); }
    });
    TAB_ELEMENTS[`forge-${f.name}`] = tag;
  }
  customElements.define('proto-add-forge-tab', class extends GaleElement {
    static styles = sheet(sharedStyles);
    render() {
      this.shadowRoot.innerHTML = addForgeForm();
      wireAddForge(this.shadowRoot);
    }
  });
  TAB_ELEMENTS['add-forge'] = 'proto-add-forge-tab';
}

// ------------------------------------------------- B: one Forges ledger tab

/** B: Add Forge as a modal stepper over the whole app. `done(forge)` runs on finish. */
function openAddForgeModal(done) {
  const host = document.querySelector('gale-app')?.shadowRoot ?? document.body;
  const el = document.createElement('proto-add-forge-modal');
  el.done = done;
  host.append(el); // inside gale-app so the colour tokens inherit
}

function installB() {
  openAddForge = openAddForgeModal;
  const i = SETTINGS_TABS.findIndex(([id]) => id === 'github');
  SETTINGS_TABS.splice(i, 1, ['forges', 'Forges']);

  customElements.define('proto-add-forge-modal', class extends GaleElement {
    static styles = sheet(`${sharedStyles}
      dialog { border: 1px solid var(--line); border-radius: 14px; padding: 22px 26px 24px; width: min(520px, 92vw);
               background: var(--surface); color: var(--ink); box-shadow: 0 20px 60px var(--shadow); }
      dialog::backdrop { background: rgba(10, 12, 16, .45); }
      .top { display: flex; justify-content: space-between; align-items: baseline; margin-bottom: 12px; }
      h2 { font: 700 22px/1.1 var(--display); letter-spacing: -.03em; margin: 0; }
      .close { border: none; background: none; color: var(--muted); }
      .steps { display: flex; gap: 6px; margin-bottom: 16px; }
      .steps span { font-size: 12px; padding: 2px 8px; border-radius: 99px; border: 1px solid var(--line); color: var(--muted); }
      .steps span.on { color: var(--ink); border-color: var(--ink); }
      .body { display: grid; gap: 14px; }
      .actions { display: flex; gap: 8px; justify-content: flex-end; margin-top: 6px; }
    `);
    #step = 0;
    #base = 'https://git.example.org';
    #name = 'example';
    render() {
      const s = this.#step;
      const steps = ['Where', 'Token', 'Checked'];
      const host = this.#base.replace('https://', '');
      const body = [
        `<label class="field">Base URL<input name="base" type="url" value="${esc(this.#base)}" class="mono" autofocus>
          <span class="hint">The instance's ROOT_URL, https, including any subpath. gale checks it is Forgejo and that it matches.</span></label>
         <label class="field">Name<input name="name" type="text" value="${esc(this.#name)}" class="mono">
          <span class="hint">Guessed from the host; short and fixed. <span class="mono">github</span> is taken.</span></label>
         <div class="actions"><button type="button" data-close>Cancel</button><button class="primary" type="button" data-step="1">Next</button></div>`,
        `<p style="margin:0">Found <strong>Forgejo 13.0.2</strong> at ${esc(host)}. It publishes no rate limit, so gale polls every 60 s.</p>
         <fieldset><legend>The token comes from</legend>
          <label><input type="radio" name="from" checked>Command</label><label><input type="radio" name="from">Value</label></fieldset>
         <label class="field">Command<input type="text" class="mono" placeholder="op read op://vault/${esc(this.#name)}/token">
          <span class="hint">Needs issue, repository and pull-request write, plus read:organization. gale polls with it and gives it to Runs as <span class="mono">FORGEJO_TOKEN</span>.</span></label>
         <div class="actions"><button type="button" data-step="0">Back</button><button class="primary" type="button" data-step="2">Add Forge</button></div>`,
        `<dl class="facts">
          <dt>Instance</dt><dd><span class="status"><span class="mark ok"></span>Forgejo 13.0.2, ROOT_URL matches</span></dd>
          <dt>gale credential</dt><dd><span class="status"><span class="mark ok"></span>Works, as cody-gale</span></dd>
          <dt>FORGEJO_TOKEN</dt><dd><span class="status"><span class="mark ok"></span>Works</span></dd></dl>
         <p class="hint warn" style="margin:0">Polling and Runs share this token's rate-limit bucket. You can give Runs their own token on the Forge later.</p>
         <div class="actions"><button type="button" data-close>Done</button><button class="primary" type="button" data-finish>Add a Consumer on ${esc(this.#name)}</button></div>`,
      ][s];
      this.shadowRoot.innerHTML = `<dialog aria-labelledby="t">
        <div class="top"><h2 id="t">Add Forge</h2><span class="proto">prototype: nothing is saved</span></div>
        <div class="steps">${steps.map((t, i) => `<span class="${i === s ? 'on' : ''}">${i + 1}. ${t}</span>`).join('')}</div>
        <div class="body">${body}</div></dialog>`;
      const dlg = this.shadowRoot.querySelector('dialog');
      if (this.isConnected && !dlg.open) dlg.showModal();
      // Re-rendering swaps the dialog out; only a real close (Esc, Cancel) removes the modal.
      dlg.addEventListener('close', () => { if (dlg.isConnected) this.remove(); });
      const keep = () => {
        const b = dlg.querySelector('[name="base"]'), n = dlg.querySelector('[name="name"]');
        if (b) this.#base = b.value;
        if (n) this.#name = n.value;
      };
      dlg.querySelector('[name="base"]')?.addEventListener('input', (e) => {
        try {
          const parts = new URL(e.target.value).hostname.split('.');
          dlg.querySelector('[name="name"]').value = parts.length > 1 ? parts[parts.length - 2] : parts[0];
        } catch { /* not a URL yet */ }
      });
      for (const btn of dlg.querySelectorAll('[data-step]')) {
        btn.addEventListener('click', () => {
          keep();
          this.#step = Number(btn.dataset.step);
          if (this.#step === 2) this.#added();
          this.render();
        });
      }
      for (const btn of dlg.querySelectorAll('[data-close]')) btn.addEventListener('click', () => dlg.close());
      dlg.querySelector('[data-finish]')?.addEventListener('click', () => {
        dlg.close();
        if (this.done) this.done(this.#name);
        else location.hash = 'add';
      });
    }
    /** Stub: the new Forge joins the list so the ledger and picker show it. */
    #added() {
      if (FORGES.some((f) => f.name === this.#name)) return;
      FORGES.push({
        name: this.#name, kind: 'forgejo', base: this.#base,
        cred: { kind: 'Token', from: 'Command', command: `op read op://vault/${this.#name}/token`, status: 'ok', user: 'cody-gale' },
        secret: { name: 'FORGEJO_TOKEN', from: 'Command', command: `op read op://vault/${this.#name}/token`, status: 'ok', same: true },
        health: 'ok', interval: 60, policy: null, consumers: [], lastPoll: 'just now',
      });
      PROTO_ADDED = this.#name;
      for (const l of document.querySelector('gale-app')?.shadowRoot?.querySelector('gale-panel')?.shadowRoot
        ?.querySelectorAll('gale-settings') ?? []) l.render();
    }
  });

  customElements.define('proto-forges-ledger', class extends GaleElement {
    static styles = sheet(`${sharedStyles}
      tr.forge { cursor: pointer; }
      tr.forge:hover td, tr.forge[aria-selected="true"] td { background: var(--sel); }
      td:first-child { padding-left: 6px; }
      .detail { border-top: 2px solid var(--ink); margin-top: 18px; padding-top: 14px; }
      .detail h3.title { font: 700 18px/1.1 var(--display); letter-spacing: -.02em; margin: 0 0 12px; display: flex; gap: 10px; align-items: baseline; }
    `);
    #sel = PROTO_ADDED ?? FORGES.find(isProblem)?.name ?? 'github';
    render() {
      const problems = FORGES.filter(isProblem);
      const f = FORGES.find((x) => x.name === this.#sel) ?? FORGES[0];
      this.shadowRoot.innerHTML = `
        <div class="row" style="justify-content:space-between;margin:0 0 12px">
          ${problems.length ? `<span class="err">${problems.length} Forge${problems.length === 1 ? ' needs' : 's need'} attention.</span>` : '<span></span>'}
          <button type="button" data-add>+ Add Forge</button></div>
        <table><thead><tr><th>Forge</th><th>Health</th><th>Poll</th><th>Consumers</th></tr></thead><tbody>
        ${FORGES.map((x) => `<tr class="forge" data-name="${x.name}" aria-selected="${x.name === f.name}">
          <td><strong>${esc(x.name)}</strong><br><span class="hint mono">${esc(x.base.replace('https://', ''))}</span></td>
          <td><span class="status"><span class="mark ${HEALTH[x.health].mark}"></span>${esc(HEALTH[x.health].word)}</span>${x.health === 'down' ? `<br><span class="hint">${esc(x.downSince)}</span>` : ''}</td>
          <td class="${intervalWarn(x) ? 'warn' : ''}">${x.health === 'unused' ? '—' : esc(fmtInterval(x.interval))}${x.policy ? '<br><span class="hint">rate-limited</span>' : ''}</td>
          <td>${x.consumers.length}</td></tr>`).join('')}
        </tbody></table>
        <div class="detail"><h3 class="title">${esc(f.name)} <span class="hint">${f.kind === 'github' ? 'GitHub' : 'Forgejo'}</span></h3>${forgeBody(f)}</div>`;
      for (const tr of this.shadowRoot.querySelectorAll('tr.forge')) {
        tr.addEventListener('click', () => { this.#sel = tr.dataset.name; this.render(); });
      }
      this.shadowRoot.querySelector('[data-add]').addEventListener('click', () => openAddForgeModal(null));
    }
  });
  TAB_ELEMENTS.forges = 'proto-forges-ledger';
}

// ------------------------------------- C: header strip + #forge= panels

function installC() {
  // Settings keeps one plain "Forges" tab that only links to the panels.
  const i = SETTINGS_TABS.findIndex(([id]) => id === 'github');
  SETTINGS_TABS.splice(i, 1, ['forges', 'Forges']);
  customElements.define('proto-forges-index', class extends GaleElement {
    static styles = sheet(`${sharedStyles} ul { list-style: none; padding: 0; margin: 0; display: grid; gap: 8px; } li { display: flex; gap: 8px; align-items: center; }`);
    render() {
      this.shadowRoot.innerHTML = `<ul>${FORGES.map((f) => `<li><span class="mark ${HEALTH[f.health].mark}"></span>
        <a href="#forge=${f.name}"><strong>${esc(f.name)}</strong></a> <span class="hint mono">${esc(f.base)}</span></li>`).join('')}</ul>
        <p class="hint">Each Forge has its own panel; the header strip shows their health. Add a Forge from Add Consumer.</p>`;
    }
  });
  TAB_ELEMENTS.forges = 'proto-forges-index';

  customElements.define('proto-forge-panel', class extends GaleElement {
    static styles = sheet(`${sharedStyles} h2 { font: 700 22px/1.1 var(--display); letter-spacing: -.03em; margin: 0 0 4px; } .kind { margin: 0 0 16px; }`);
    render() {
      const f = FORGES.find((x) => x.name === this.getAttribute('name'));
      this.shadowRoot.innerHTML = f
        ? `<h2>${esc(f.name)}</h2><p class="kind hint">${f.kind === 'github' ? 'GitHub' : 'Forgejo'} Forge</p>${forgeBody(f)}`
        : '<p>No such Forge.</p>';
    }
  });
  PANELS.forge = (route) => {
    const el = document.createElement('proto-forge-panel');
    el.setAttribute('name', route.forge);
    return el;
  };


  // The header strip, injected next to the capacity meter.
  customElements.define('proto-forge-strip', class extends GaleElement {
    static styles = sheet(`
      :host { display: flex; gap: 6px; flex-wrap: wrap; align-items: center; }
      a { display: inline-flex; gap: 6px; align-items: center; text-decoration: none; color: var(--ink);
          border: 1px solid var(--line); border-radius: 99px; padding: 3px 10px; font-size: 13px; background: var(--surface); }
      a.problem { border-color: var(--c); }
      a.down { --c: var(--waiting); } a.failing { --c: var(--attention); }
      a.idle { color: var(--muted); }
      .why { color: var(--muted); }
    `);
    render() {
      this.shadowRoot.innerHTML = FORGES.map((f) => {
        const h = HEALTH[f.health];
        const cls = isProblem(f) ? `problem ${f.health}` : f.health === 'unused' ? 'idle' : '';
        const why = f.health === 'down' ? `Down ${f.downSince}` : f.health === 'failing' ? 'credential' : intervalWarn(f) ? fmtInterval(f.interval) : '';
        return `<a href="#forge=${f.name}" class="${cls}" title="${esc(healthLine(f))}"><span class="mark ${h.mark}"></span>${esc(f.name)}${why ? ` <span class="why">${esc(why)}</span>` : ''}</a>`;
      }).join('');
    }
  });
  const inject = () => {
    const app = document.querySelector('gale-app');
    const header = app?.shadowRoot?.querySelector('header');
    if (!header) return requestAnimationFrame(inject);
    if (header.querySelector('proto-forge-strip')) return;
    header.style.gridTemplateColumns = 'auto auto 1fr minmax(140px, 240px) auto auto';
    header.querySelector('gale-capacity').after(document.createElement('proto-forge-strip'));
    return undefined;
  };
  requestAnimationFrame(inject);
}

({ A: installA, B: installB, C: installC })[variant]();
