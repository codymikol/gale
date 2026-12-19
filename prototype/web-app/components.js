// PROTOTYPE: throwaway. Leaf Custom Elements shared by all three variants.
// These are the candidates for gale's real component inventory; the variants differ only in layout.
import {
  store, dispatch, consumer, run, conditions, capacity, isLive, controlsFor, stateLabel, fmtAgo, openLog, closeLog,
} from './store.js';

export const base = new CSSStyleSheet();
base.replaceSync(`
  :host { display: block; color: var(--fg); font: 13px/1.45 var(--sans); }
  * { box-sizing: border-box; }
  button { font: inherit; border: 1px solid var(--line); background: var(--panel); color: var(--fg); padding: 2px 8px; border-radius: 4px; cursor: pointer; }
  button:hover { border-color: var(--fg-dim); }
  button.danger { color: var(--bad); border-color: color-mix(in srgb, var(--bad) 50%, transparent); }
  button.primary { background: var(--accent); color: var(--accent-fg); border-color: var(--accent); }
  a, .link { color: var(--accent); cursor: pointer; text-decoration: none; }
  .dim { color: var(--fg-dim); }
  .mono { font-family: var(--mono); font-size: 12px; }
  .badge { display: inline-block; padding: 0 6px; border-radius: 999px; font-size: 11px; border: 1px solid currentColor; white-space: nowrap; }
  .t-starting { color: var(--info); } .t-running { color: var(--accent); } .t-gating { color: var(--violet); }
  .t-complete { color: var(--good); } .t-bad, .t-failed, .t-startup-failed, .t-lost { color: var(--bad); }
  .t-warn, .t-recoverable, .t-ambiguous, .t-stopping, .t-cancelling { color: var(--warn); }
  .t-info { color: var(--info); } .t-declined, .t-cancelled { color: var(--fg-dim); }
  .kind { font-family: var(--mono); font-size: 11px; color: var(--fg-dim); }
  table { border-collapse: collapse; width: 100%; }
  th { text-align: left; font-weight: 500; color: var(--fg-dim); font-size: 11px; text-transform: uppercase; letter-spacing: .04em; }
  th, td { padding: 4px 8px; border-bottom: 1px solid var(--line); vertical-align: top; }
  .row { display: flex; gap: 8px; align-items: center; flex-wrap: wrap; }
  input, select { font: inherit; background: var(--bg); color: var(--fg); border: 1px solid var(--line); border-radius: 4px; padding: 4px 6px; }
`);

const actLabels = { stop: 'Stop', cancel: 'Cancel', kill: 'Force kill', retry: 'Retry', recover: 'Recover' };
export const tone = (r) => r.overlay ?? (r.state === 'settled' ? r.outcome : r.state);

// Base: shadow root with the shared sheet, re-render on every store change, and
// `data-act` / `data-nav` click delegation.
export class El extends HTMLElement {
  static css = '';
  static live = true;
  connectedCallback() {
    if (!this.shadowRoot) {
      this.attachShadow({ mode: 'open' });
      const own = new CSSStyleSheet(); own.replaceSync(this.constructor.css);
      this.shadowRoot.adoptedStyleSheets = [base, own];
      this.shadowRoot.addEventListener('click', (e) => {
        const a = e.target.closest('[data-act]');
        if (a) { e.stopPropagation(); dispatch(a.dataset.act, { ...a.dataset }); return; }
        const n = e.target.closest('[data-nav]');
        if (n) { e.stopPropagation(); this.dispatchEvent(new CustomEvent('nav', { detail: n.dataset.nav, bubbles: true, composed: true })); }
      });
    }
    this._r = () => this.render();
    if (this.constructor.live) store.addEventListener('change', this._r);
    this.render();
  }
  disconnectedCallback() { store.removeEventListener('change', this._r); }
  get s() { return store.state; }
  render() {}
}
const def = (name, cls) => customElements.get(name) || customElements.define(name, cls);

// <gale-state run-id>: a Run's state, with overlay and phase.
export const stateBadge = (r) =>
  `<span class="badge t-${tone(r)}">${stateLabel(r)}${r.phase ? ' · ' + r.phase : ''}</span>`;

// <gale-run-controls run-id>: exactly the controls the Run's state allows.
def('gale-run-controls', class extends El {
  static css = `:host { display: inline-flex; gap: 4px; }`;
  render() {
    const r = run(this.getAttribute('run-id'));
    if (!r) return;
    const acts = controlsFor(r);
    const waiting = r.overlay === 'cancelling' && !acts.length ? `<span class="dim">cancelling… Force kill after 5s</span>` : '';
    this.shadowRoot.innerHTML = waiting + acts.map((a) =>
      `<button data-act="${a}" data-id="${r.id}" class="${a === 'kill' || a === 'cancel' ? 'danger' : ''}">${actLabels[a]}</button>`).join('');
  }
});

// <gale-conditions consumer>: a Consumer's blocking conditions as badges.
def('gale-conditions', class extends El {
  static css = `:host { display: inline-flex; gap: 4px; flex-wrap: wrap; }`;
  render() {
    const c = consumer(this.getAttribute('consumer'));
    const cs = conditions(c);
    this.shadowRoot.innerHTML = cs.length
      ? cs.map((x) => `<span class="badge t-${x.tone}" title="${x.why}">${x.label}</span>`).join('')
      : `<span class="badge t-complete">OK</span>`;
  }
});

// <gale-consumer-actions consumer>: Pause / Resume.
def('gale-consumer-actions', class extends El {
  static css = `:host { display: inline-flex; gap: 4px; }`;
  render() {
    const c = consumer(this.getAttribute('consumer'));
    this.shadowRoot.innerHTML = c.paused || c.unhealthy
      ? `<button data-act="resume" data-consumer="${c.name}">Resume${c.unhealthy ? ' (clear Unhealthy)' : ''}</button>`
      : `<button data-act="pause" data-consumer="${c.name}">Pause</button>`;
  }
});

// <gale-capacity [variant=bar|strip]>: Capacity used by each live Run and by Prepare.
def('gale-capacity', class extends El {
  static css = `
    .bar { display: flex; height: 10px; border-radius: 3px; overflow: hidden; background: var(--line); }
    :host([variant=strip]) .bar { height: 34px; }
    .seg { border-right: 1px solid var(--bg); background: var(--accent); color: var(--accent-fg); font: 11px var(--mono); overflow: hidden; white-space: nowrap; padding: 2px 4px; cursor: pointer; }
    .seg.prep { background: repeating-linear-gradient(45deg, var(--info), var(--info) 4px, transparent 4px, transparent 8px); color: var(--fg); }
    .seg:nth-child(3n+2) { filter: brightness(.85); } .seg:nth-child(3n) { filter: brightness(.7); }
    .legend { display: flex; justify-content: space-between; font-size: 11px; margin-top: 3px; }
    :host(:not([variant=strip])) .seg { font-size: 0; }`;
  render() {
    const k = capacity();
    const pct = (g) => `${(g / k.total) * 100}%`;
    this.shadowRoot.innerHTML = `
      <div class="bar" title="Capacity on Host ${this.s.host.name}">
        ${k.runs.map((r) => `<div class="seg" style="width:${pct(r.gib)}" data-nav="run/${r.id}" title="${r.label}: ${r.gib} GiB">${r.label} ${r.gib}G</div>`).join('')}
        ${k.prepares ? `<div class="seg prep" style="width:${pct(k.prepares)}" title="Prepare reservation">Prepare 2G</div>` : ''}
      </div>
      <div class="legend"><span>${k.used.toFixed(1)} / ${k.total.toFixed(1)} GiB</span><span class="dim">${k.free.toFixed(1)} free · ${k.runs.length} Runs</span></div>`;
  }
});

// <gale-queue [consumer]>: one Consumer's Queue, or every Queue in admission order.
def('gale-queue', class extends El {
  static css = `
    .st { font-size: 11px; } .st.eligible { color: var(--good); } .st.blocked { color: var(--fg-dim); }
    .st.touch-gated { color: var(--warn); } .st.stranded { color: var(--bad); } .st.recover { color: var(--violet); }
    tr.next td { background: color-mix(in srgb, var(--accent) 10%, transparent); }`;
  render() {
    const cn = this.getAttribute('consumer');
    const items = this.s.queue.filter((i) => !cn || i.consumer === cn);
    const rank = { recover: 0, eligible: 1, 'touch-gated': 2, blocked: 3, stranded: 4 };
    items.sort((a, b) => (rank[a.status] - rank[b.status]) || ((a.order ?? 999) - (b.order ?? 999)));
    if (!items.length) { this.shadowRoot.innerHTML = `<p class="dim">Queue empty.</p>`; return; }
    this.shadowRoot.innerHTML = `<table>
      <tr><th>#</th>${cn ? '' : '<th>Consumer</th>'}<th>Issue</th><th>Kind</th><th>Status</th><th>Why not running</th><th></th></tr>
      ${items.map((i) => `<tr class="${i.runNext ? 'next' : ''}">
        <td class="dim mono">${i.order && (i.status === 'eligible' || i.status === 'recover') ? i.order : ''}</td>
        ${cn ? '' : `<td><a data-nav="consumer/${i.consumer}">${i.consumer}</a></td>`}
        <td><span class="mono dim">#${i.n}</span> ${i.title}</td>
        <td class="kind">${i.kind}${i.kind === 'dispatch' ? ' P' + i.tier : ''}</td>
        <td><span class="st ${i.status}">${i.status}</span></td>
        <td class="dim">${i.reason || i.verdict || ''}${i.runNext ? ' · <b>Run next</b>' : ''}</td>
        <td>${i.status === 'eligible' && !i.runNext ? `<button data-act="runNext" data-consumer="${i.consumer}" data-n="${i.n}">Run next</button>` : ''}
            ${i.status === 'stranded' ? `<a class="dim" title="fix by hand on GitHub">open issue ↗</a>` : ''}</td>
      </tr>`).join('')}
    </table>`;
  }
});

// <gale-runs-table [consumer] [filter=live|ended]>: Runs as a dense table.
def('gale-runs-table', class extends El {
  static css = `tr { cursor: pointer; } tr:hover td { background: color-mix(in srgb, var(--fg) 4%, transparent); } tr.sel td { background: color-mix(in srgb, var(--accent) 12%, transparent); }`;
  render() {
    const cn = this.getAttribute('consumer'); const f = this.getAttribute('filter'); const sel = this.getAttribute('selected');
    const rs = this.s.runs.filter((r) => (!cn || r.consumer === cn) && (!f || (f === 'live') === isLive(r)));
    if (!rs.length) { this.shadowRoot.innerHTML = `<p class="dim">No Runs.</p>`; return; }
    this.shadowRoot.innerHTML = `<table>
      <tr><th>Run</th>${cn ? '' : '<th>Consumer</th>'}<th>Issue</th><th>Kind</th><th>State</th><th>Age</th><th></th></tr>
      ${rs.map((r) => `<tr data-nav="run/${r.id}" class="${String(r.id) === sel ? 'sel' : ''}">
        <td class="mono dim">${r.id}</td>${cn ? '' : `<td>${r.consumer}</td>`}
        <td><span class="mono dim">#${r.n}</span> ${r.title}</td><td class="kind">${r.kind}</td>
        <td>${stateBadge(r)}${r.reason ? ` <span class="dim">${r.reason}</span>` : ''}</td>
        <td class="dim">${fmtAgo(r.started)}</td>
        <td><gale-run-controls run-id="${r.id}"></gale-run-controls></td></tr>`).join('')}
    </table>`;
  }
});

// <gale-log run-id>: a Run's log stream (one SSE connection, open only while mounted).
// Appends instead of re-rendering so scroll position survives.
def('gale-log', class extends HTMLElement {
  connectedCallback() {
    this.id_ = Number(this.getAttribute('run-id'));
    const root = this.shadowRoot ?? this.attachShadow({ mode: 'open' });
    const own = new CSSStyleSheet(); own.replaceSync(`
      :host { display: flex; flex-direction: column; min-height: 0; }
      .bar { display: flex; gap: 10px; padding: 4px 8px; font-size: 11px; border-bottom: 1px solid var(--line); }
      pre { flex: 1; margin: 0; overflow: auto; padding: 8px; background: var(--term); color: var(--term-fg); font: 12px/1.5 var(--mono); min-height: 160px; }
      .output { } .report { color: var(--violet); } .pass { color: var(--info); }
      .hide-output .output, .hide-report .report, .hide-pass .pass { display: none; }
      .src { opacity: .5; display: inline-block; width: 6ch; }`);
    root.adoptedStyleSheets = [base, own];
    root.innerHTML = `<div class="bar"><span class="dim">log · SSE /api/runs/${this.id_}/log</span>
      ${['output', 'report', 'pass'].map((s) => `<label><input type="checkbox" checked data-src="${s}"> ${s}</label>`).join('')}</div><pre></pre>`;
    this.pre = root.querySelector('pre');
    root.querySelectorAll('[data-src]').forEach((cb) => cb.onchange = () => this.pre.classList.toggle('hide-' + cb.dataset.src, !cb.checked));
    for (const l of store.state.logs.get(this.id_) ?? []) this.add(l);
    this._l = (e) => e.detail.id === this.id_ && this.add(e.detail.line);
    store.addEventListener('log', this._l);
    openLog(this.id_);
  }
  disconnectedCallback() { store.removeEventListener('log', this._l); closeLog(this.id_); }
  add(l) {
    const stick = this.pre.scrollTop + this.pre.clientHeight >= this.pre.scrollHeight - 4;
    const d = document.createElement('div'); d.className = l.src;
    d.innerHTML = `<span class="src">${l.src}</span>`; d.append(l.text);
    this.pre.append(d);
    if (stick) this.pre.scrollTop = this.pre.scrollHeight;
  }
});

// <gale-run-summary run-id>: header facts for one Run (no log).
def('gale-run-summary', class extends El {
  static css = `dl { display: grid; grid-template-columns: max-content 1fr; gap: 2px 12px; margin: 8px 0; } dt { color: var(--fg-dim); } dd { margin: 0; } h2 { margin: 0 0 4px; font-size: 16px; font-weight: 600; }`;
  render() {
    const r = run(this.getAttribute('run-id'));
    if (!r) { this.shadowRoot.innerHTML = '<p class="dim">Run not found.</p>'; return; }
    this.shadowRoot.innerHTML = `
      ${this.hasAttribute('compact') ? '' : `<h2><span class="mono dim">${r.consumer}#${r.n}</span> ${r.title}</h2>`}
      <div class="row">${stateBadge(r)} <span class="kind">${r.kind}</span> <gale-run-controls run-id="${r.id}"></gale-run-controls></div>
      <dl><dt>Run</dt><dd class="mono">${r.id}</dd>
        <dt>Consumer</dt><dd><a data-nav="consumer/${r.consumer}">${r.consumer}</a></dd>
        <dt>Revision</dt><dd class="mono">${r.rev}</dd>
        <dt>Footprint</dt><dd>${r.footprint} GiB</dd>
        <dt>Started</dt><dd>${fmtAgo(r.started)} ago${r.ended ? ` · ended ${fmtAgo(r.ended)} ago` : ''}</dd>
        ${r.reason ? `<dt>Reason</dt><dd>${r.reason}</dd>` : ''}
        <dt>Issue</dt><dd><a>github.com/${consumer(r.consumer)?.repo}/issues/${r.n} ↗</a></dd></dl>`;
  }
});

// <gale-add-consumer>: add a GitHub repo as a Consumer. Not live, so typing isn't clobbered.
def('gale-add-consumer', class extends El {
  static live = false;
  static css = `form { display: grid; gap: 8px; max-width: 420px; } label { display: grid; gap: 2px; font-size: 12px; }`;
  render() {
    this.shadowRoot.innerHTML = `<form>
      <label>GitHub repo <input name="repo" placeholder="owner/name" required pattern="[^/]+/[^/]+"></label>
      <label>Consumer flake path <input name="flakePath" placeholder="." value="."></label>
      <label>Max concurrent Runs <input name="cap" type="number" min="1" value="1"></label>
      <p class="dim">gale clones into <span class="mono">~/.gale/repos/&lt;name&gt;</span>, then Prepares the default branch tip. Secrets are set separately.</p>
      <div><button class="primary">Add Consumer</button></div></form>`;
    this.shadowRoot.querySelector('form').onsubmit = (e) => {
      e.preventDefault();
      const d = Object.fromEntries(new FormData(e.target));
      dispatch('addConsumer', d);
      this.dispatchEvent(new CustomEvent('nav', { detail: 'consumer/' + d.repo.split('/').pop(), bubbles: true, composed: true }));
    };
  }
});

// <gale-activity>: recent actions with their Actor.
def('gale-activity', class extends El {
  static css = `ul { list-style: none; margin: 0; padding: 0; } li { padding: 2px 0; border-bottom: 1px solid var(--line); font-size: 12px; } .who { display: inline-block; width: 7ch; color: var(--fg-dim); }`;
  render() {
    const n = Number(this.getAttribute('limit') ?? 15);
    this.shadowRoot.innerHTML = `<ul>${this.s.activity.slice(0, n).map((a) =>
      `<li><span class="who">${a.actor}</span>${a.text} <span class="dim">${fmtAgo(a.t)}</span></li>`).join('')}</ul>`;
  }
});

// <gale-debug>: surfaces prototype state: open streams vs the 6-connection budget.
def('gale-debug', class extends El {
  static css = `:host { font: 11px var(--mono); color: var(--fg-dim); }`;
  render() {
    const n = 1 + this.s.streams.logs.size;
    this.shadowRoot.innerHTML = `SSE: ${n}/6 connections (state + ${this.s.streams.logs.size} log)`;
  }
});
