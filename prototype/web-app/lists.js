// PROTOTYPE: throwaway. Variants D, E and F: permutations of C (Consumer swimlanes).
// All three keep C's right-hand drawer and replace the lanes with plain lists of issues, filterable by state.
//   D: one flat list, filter chips on top.
//   E: sections per state group, filter rail on the left (groups, fine-grained states, Consumers).
//   F: issues grouped under slim Consumer headers, a segmented state filter on top.
// Drawer routes (shared): #issue=<consumer>/<n> · #run=<id> · #consumer=<name> · #add
import { El, stateBadge, tone } from './components.js';
import { store, isLive, consumer, conditions, run, fmtAgo, stateLabel } from './store.js';

const def = (n, c) => customElements.get(n) || customElements.define(n, c);

// ---- the issue model: one row per issue gale knows about, from the Queue and from Runs ----
export const GROUPS = [
  ['attention', 'Needs attention', ['stranded', 'startup-failed', 'failed', 'ambiguous', 'recoverable', 'lost']],
  ['live', 'Live', ['starting', 'running', 'gating', 'stopping', 'cancelling']],
  ['queued', 'Queued', ['eligible', 'recover']],
  ['waiting', 'Waiting', ['touch-gated', 'blocked']],
  ['done', 'Done', ['complete', 'declined', 'cancelled']],
];
const groupOf = (status) => GROUPS.find((g) => g[2].includes(status))?.[0] ?? 'done';

export function rows() {
  const S = store.state;
  const by = new Map();
  const get = (cn, n) => {
    const k = `${cn}/${n}`;
    if (!by.has(k)) by.set(k, { key: k, consumer: cn, n, runs: [] });
    return by.get(k);
  };
  for (const r of S.runs) { const x = get(r.consumer, r.n); x.title = r.title; x.kind ??= r.kind; x.runs.push(r); }
  for (const q of S.queue) { const x = get(q.consumer, q.n); Object.assign(x, { title: q.title, kind: q.kind, item: q }); }
  const out = [];
  for (const x of by.values()) {
    const last = x.runs[0];
    if (last && isLive(last)) {
      x.status = last.overlay ?? last.state; x.why = last.phase ?? ''; x.kind = last.kind; x.t = last.started;
    } else if (x.item) {
      x.status = x.item.status; x.why = x.item.reason || x.item.verdict || ''; x.t = null;
      if (x.item.runNext) x.why += ' · Run next';
    } else {
      x.status = last.state === 'settled' ? last.outcome : last.state; x.why = last.reason ?? ''; x.t = last.ended;
      if (last.retried) x.status = 'complete'; // superseded; a real model would show "retried"
    }
    x.group = groupOf(x.status);
    x.run = last;
    out.push(x);
  }
  const gi = (g) => GROUPS.findIndex((y) => y[0] === g);
  return out.sort((a, b) => gi(a.group) - gi(b.group) || (a.item?.order ?? 999) - (b.item?.order ?? 999) || (b.t ?? 0) - (a.t ?? 0));
}

// ---- filter state, shared by the list, the chips and the rail ----
export const filter = Object.assign(new EventTarget(), {
  groups: new Set(), statuses: new Set(), consumers: new Set(), text: '',
  set(k, v) { this[k] = v; this.dispatchEvent(new Event('change')); },
  toggle(k, v) { this[k].has(v) ? this[k].delete(v) : this[k].add(v); this.dispatchEvent(new Event('change')); },
  clear(k) { this[k].clear(); this.dispatchEvent(new Event('change')); },
  match(x, ignore = '') {
    if (ignore !== 'groups' && this.groups.size && !this.groups.has(x.group)) return false;
    if (ignore !== 'statuses' && this.statuses.size && !this.statuses.has(x.status)) return false;
    if (ignore !== 'consumers' && this.consumers.size && !this.consumers.has(x.consumer)) return false;
    if (this.text && !`${x.consumer}#${x.n} ${x.title} ${x.why}`.toLowerCase().includes(this.text.toLowerCase())) return false;
    return true;
  },
});

// An El that also re-renders on filter change.
class FEl extends El {
  connectedCallback() { super.connectedCallback(); this._f = () => this.render(); filter.addEventListener('change', this._f); }
  disconnectedCallback() { super.disconnectedCallback(); filter.removeEventListener('change', this._f); }
}

const selected = () => (location.hash.match(/issue=([^&]+)/) ?? [])[1];
const statusBadge = (x) => `<span class="badge t-${x.run && isLive(x.run) ? tone(x.run) : x.status}">${x.status}</span>`;
const rowCss = `
  .r { display: grid; grid-template-columns: 104px var(--cons, 70px) minmax(150px, 2fr) 70px minmax(0, 1fr) 34px auto; gap: 10px; align-items: center;
       padding: 6px 10px; border-bottom: 1px solid var(--line); cursor: pointer; }
  .r:hover { background: color-mix(in srgb, var(--fg) 4%, transparent); }
  .r.sel { background: color-mix(in srgb, var(--accent) 12%, transparent); }
  .why { color: var(--fg-dim); font-size: 12px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .ttl { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .t-eligible { color: var(--good); } .t-recover { color: var(--violet); } .t-touch-gated { color: var(--warn); }
  .t-blocked { color: var(--fg-dim); } .t-stranded { color: var(--bad); }
  .empty { padding: 20px 10px; color: var(--fg-dim); }
  button { white-space: nowrap; }`;
function rowHtml(x, { showConsumer = true } = {}) {
  const ctl = x.run && isLive(x.run) ? `<gale-run-controls run-id="${x.run.id}"></gale-run-controls>`
    : x.status === 'eligible' && !x.item?.runNext ? `<button data-act="runNext" data-consumer="${x.consumer}" data-n="${x.n}">Run next</button>`
    : x.run && !x.item ? `<gale-run-controls run-id="${x.run.id}"></gale-run-controls>` : '';
  return `<div class="r ${selected() === x.key ? 'sel' : ''}" data-nav="issue/${x.key}">
    <span>${statusBadge(x)}</span>
    ${showConsumer ? `<span>${x.consumer}</span>` : '<span></span>'}
    <span class="ttl"><span class="mono dim">#${x.n}</span> ${x.title}</span>
    <span class="kind">${x.kind}${x.item?.kind === 'dispatch' ? ' P' + x.item.tier : ''}</span>
    <span class="why" title="${x.why}">${x.why}</span>
    <span class="dim">${x.t ? fmtAgo(x.t) : ''}</span>
    <span>${ctl}</span></div>`;
}

// ---- the shared drawer (what C got right) ----
def('vl-drawer', class extends HTMLElement {
  connectedCallback() {
    this.innerHTML = `<style>
      vl-drawer { display: grid; grid-template-rows: auto 1fr; width: 0; overflow: hidden; border-left: 1px solid var(--line); background: var(--panel); position: relative; }
      vl-drawer.on { width: min(580px, 40vw); }
      vl-drawer .x { position: absolute; right: 10px; top: 10px; z-index: 1; }
      vl-drawer .head { padding: 12px 14px 0; overflow: auto; max-height: 50vh; }
      vl-drawer gale-log { padding-bottom: 50px; }
      vl-drawer button { font: inherit; border: 1px solid var(--line); background: var(--panel); color: var(--fg); padding: 2px 8px; border-radius: 4px; cursor: pointer; }
    </style>`;
    this._h = () => this.show();
    addEventListener('hashchange', this._h);
    // An issue drawer follows the issue: when a new Run starts for it, swap to that Run's log.
    this._c = () => {
      const m = location.hash.match(/issue=([^/]+)\/(\d+)/);
      const latest = m && store.state.runs.find((r) => r.consumer === m[1] && r.n === Number(m[2]));
      if (m && (latest?.id ?? null) !== this.logId) this.show();
    };
    store.addEventListener('change', this._c);
    this.show();
  }
  disconnectedCallback() { removeEventListener('hashchange', this._h); store.removeEventListener('change', this._c); }
  show() {
    this.logId = null;
    const h = location.hash;
    const issue = (h.match(/issue=([^/]+)\/(\d+)/) ?? []).slice(1);
    const runId = (h.match(/run=(\d+)/) ?? [])[1];
    const cons = (h.match(/consumer=([^&]+)/) ?? [])[1];
    let body = '';
    if (issue.length) {
      const live = store.state.runs.find((r) => r.consumer === issue[0] && r.n === Number(issue[1]));
      this.logId = live?.id ?? null;
      body = `<div class="head"><vl-issue-head consumer="${issue[0]}" n="${issue[1]}"></vl-issue-head></div>${live ? `<gale-log run-id="${live.id}"></gale-log>` : '<div></div>'}`;
    } else if (runId) {
      body = `<div class="head"><gale-run-summary run-id="${runId}"></gale-run-summary></div><gale-log run-id="${runId}"></gale-log>`;
    } else if (cons) {
      body = `<div class="head"><vl-consumer-head consumer="${cons}"></vl-consumer-head></div><div></div>`;
    } else if (h.includes('add')) {
      body = `<div class="head"><h3 style="margin:0 0 10px">Add Consumer</h3><gale-add-consumer></gale-add-consumer></div><div></div>`;
    }
    this.classList.toggle('on', !!body);
    this.querySelectorAll(':scope > :not(style)').forEach((n) => n.remove());
    if (body) this.insertAdjacentHTML('beforeend', `<button class="x" onclick="location.hash=''">✕</button>` + body);
  }
});

// Issue header: the issue's status and why, then its latest Run, then earlier Runs.
def('vl-issue-head', class extends El {
  static css = `h2 { margin: 0 30px 6px 0; font-size: 16px; font-weight: 600; } h4 { font-size: 11px; text-transform: uppercase; color: var(--fg-dim); font-weight: 500; margin: 14px 0 4px; }
    .why { margin: 6px 0; color: var(--fg-dim); } ul { margin: 0; padding-left: 16px; }`;
  render() {
    const cn = this.getAttribute('consumer'); const n = Number(this.getAttribute('n'));
    const x = rows().find((r) => r.key === `${cn}/${n}`);
    if (!x) { this.shadowRoot.innerHTML = '<p class="dim">Gone from every Queue.</p>'; return; }
    const [latest, ...earlier] = x.runs;
    this.shadowRoot.innerHTML = `<h2><span class="mono dim">${cn}#${n}</span> ${x.title}</h2>
      <div class="row">${statusBadge(x)} <span class="kind">${x.kind}</span> <a data-nav="consumer/${cn}">${cn}</a> <gale-conditions consumer="${cn}"></gale-conditions>
        ${x.status === 'eligible' && !x.item?.runNext ? `<button data-act="runNext" data-consumer="${cn}" data-n="${n}">Run next</button>` : ''}</div>
      ${x.why ? `<div class="why">${x.why}</div>` : ''}
      ${latest ? `<h4>Latest Run</h4><gale-run-summary compact run-id="${latest.id}"></gale-run-summary>` : '<p class="dim">No Runs yet.</p>'}
      ${earlier.length ? `<h4>Earlier Runs</h4><ul>${earlier.map((r) => `<li><a data-nav="run/${r.id}">Run ${r.id}</a> ${stateBadge(r)} <span class="dim">${fmtAgo(r.started)} ago</span></li>`).join('')}</ul>` : ''}`;
  }
});

def('vl-consumer-head', class extends El {
  static css = `h2 { margin: 0 30px 6px 0; font-size: 16px; } dl { display: grid; grid-template-columns: max-content 1fr; gap: 3px 12px; } dt { color: var(--fg-dim); } dd { margin: 0; } li { color: var(--fg-dim); }`;
  render() {
    const c = consumer(this.getAttribute('consumer'));
    const live = store.state.runs.filter((r) => isLive(r) && r.consumer === c.name).length;
    this.shadowRoot.innerHTML = `<h2>${c.name} <span class="dim" style="font-weight:400">${c.repo}</span></h2>
      <div class="row"><gale-conditions consumer="${c.name}"></gale-conditions><gale-consumer-actions consumer="${c.name}"></gale-consumer-actions></div>
      <ul>${conditions(c).map((x) => `<li>${x.label}: ${x.why}</li>`).join('')}</ul>
      <dl><dt>Prepared revision</dt><dd class="mono">${c.prepared?.rev ?? 'none'}${c.tip !== c.prepared?.rev ? ` (tip ${c.tip})` : ''}</dd>
        <dt>Flake path</dt><dd class="mono">${c.flakePath}</dd><dt>Footprint</dt><dd>${c.footprint} GiB</dd><dt>Runs</dt><dd>${live} / ${c.cap}</dd></dl>
      <p class="dim">Settings and per-Consumer Secrets would go here. Not prototyped.</p>`;
  }
});

// ---- app shell shared by D/E/F: header, a variant-specific body, the drawer ----
function shell(host, bodyHtml, css) {
  host.innerHTML = `<style>
    ${host.localName} { display: grid; grid-template-rows: auto 1fr; height: 100%; }
    ${host.localName} header { display: flex; gap: 16px; align-items: center; padding: 10px 18px; border-bottom: 1px solid var(--line); }
    ${host.localName} .logo { font-weight: 700; font-size: 16px; } ${host.localName} gale-capacity { width: 300px; }
    ${host.localName} .wrap { display: grid; grid-template-columns: 1fr auto; min-height: 0; }
    ${host.localName} .main { overflow: auto; min-height: 0; padding-bottom: 70px; }
    ${host.localName} input[type=search] { font: inherit; background: var(--bg); color: var(--fg); border: 1px solid var(--line); border-radius: 5px; padding: 5px 8px; width: 260px; }
    ${host.localName} header button { font: inherit; border: 1px solid var(--line); background: var(--panel); color: var(--fg); padding: 4px 10px; border-radius: 5px; cursor: pointer; }
    ${css}
  </style>
  <header><span class="logo">gale</span><gale-capacity></gale-capacity>
    <input type="search" placeholder="Filter issues…" value="${filter.text}">
    <span style="flex:1"></span><gale-debug></gale-debug><button class="add">+ Consumer</button></header>
  <div class="wrap">${bodyHtml}<vl-drawer></vl-drawer></div>`;
  host.querySelector('input[type=search]').oninput = (e) => filter.set('text', e.target.value);
  host.querySelector('.add').onclick = () => (location.hash = 'add');
  host.addEventListener('nav', (e) => {
    const [k, ...rest] = e.detail.split('/');
    location.hash = `${k}=${rest.join('/')}`;
  });
  // keep the row highlight in step with the drawer
  host._h = () => host.querySelectorAll('[data-list]').forEach((l) => l.render());
  addEventListener('hashchange', host._h);
}
const unshell = (host) => removeEventListener('hashchange', host._h);
const resetFilter = () => { filter.groups.clear(); filter.statuses.clear(); filter.consumers.clear(); };

// ---- D: flat list + chips ----
def('vd-app', class extends HTMLElement {
  connectedCallback() {
    resetFilter(); filter.groups.add('attention'); filter.groups.add('live'); filter.groups.add('queued');
    shell(this, `<div class="main"><vd-chips></vd-chips><vd-list data-list></vd-list></div>`, '');
  }
  disconnectedCallback() { unshell(this); }
});
def('vd-chips', class extends FEl {
  static css = `:host { position: sticky; top: 0; background: var(--bg); z-index: 1; padding: 10px 10px 8px; border-bottom: 1px solid var(--line); }
    .chip { border: 1px solid var(--line); border-radius: 999px; padding: 3px 10px; cursor: pointer; font-size: 12px; user-select: none; }
    .chip.on { background: var(--accent); color: var(--accent-fg); border-color: var(--accent); }
    .chip b { font-weight: 600; margin-left: 4px; } .sep { width: 1px; height: 20px; background: var(--line); margin: 0 4px; }
    .chip.c-attention:not(.on) b { color: var(--bad); }`;
  render() {
    const all = rows().filter((x) => filter.match(x, 'groups'));
    const byC = rows().filter((x) => filter.match(x, 'consumers'));
    this.shadowRoot.innerHTML = `<div class="row">
      <span class="chip ${filter.groups.size ? '' : 'on'}" data-g="">All<b>${all.length}</b></span>
      ${GROUPS.map(([k, label]) => `<span class="chip c-${k} ${filter.groups.has(k) ? 'on' : ''}" data-g="${k}">${label}<b>${all.filter((x) => x.group === k).length}</b></span>`).join('')}
      <span class="sep"></span>
      ${store.state.consumers.map((c) => {
        const bad = conditions(c).length;
        return `<span class="chip ${filter.consumers.has(c.name) ? 'on' : ''}" data-c="${c.name}" title="${conditions(c).map((x) => x.label).join(', ')}">${c.name}${bad ? ' ⚠' : ''}<b>${byC.filter((x) => x.consumer === c.name).length}</b></span>`;
      }).join('')}</div>`;
    this.shadowRoot.querySelectorAll('[data-g]').forEach((e) => e.onclick = () => (e.dataset.g ? filter.toggle('groups', e.dataset.g) : filter.clear('groups')));
    this.shadowRoot.querySelectorAll('[data-c]').forEach((e) => e.onclick = () => filter.toggle('consumers', e.dataset.c));
  }
});
def('vd-list', class extends FEl {
  static css = rowCss;
  render() {
    const xs = rows().filter((x) => filter.match(x));
    this.shadowRoot.innerHTML = xs.map((x) => rowHtml(x)).join('') || '<div class="empty">Nothing matches.</div>';
  }
});

// ---- E: sections + filter rail ----
def('ve-app', class extends HTMLElement {
  connectedCallback() {
    resetFilter();
    shell(this, `<div style="display:grid;grid-template-columns:220px 1fr;min-height:0"><ve-rail></ve-rail><div class="main"><ve-list data-list></ve-list></div></div>`, '');
  }
  disconnectedCallback() { unshell(this); }
});
def('ve-rail', class extends FEl {
  static css = `:host { border-right: 1px solid var(--line); padding: 12px 10px 70px; overflow: auto; background: var(--panel); }
    h4 { font-size: 11px; text-transform: uppercase; color: var(--fg-dim); font-weight: 500; margin: 14px 0 4px; display: flex; justify-content: space-between; }
    h4 a { text-transform: none; font-weight: 400; }
    label { display: flex; gap: 6px; align-items: center; padding: 2px 0; cursor: pointer; } label.sub { padding-left: 20px; font-size: 12px; }
    .n { margin-left: auto; color: var(--fg-dim); font-size: 11px; } .i { color: var(--fg-dim); font-size: 11px; cursor: pointer; }`;
  render() {
    const R = rows();
    const forS = R.filter((x) => filter.match(x, 'statuses'));
    const forC = R.filter((x) => filter.match(x, 'consumers'));
    this.shadowRoot.innerHTML = `<h4>State ${filter.statuses.size ? '<a data-clear="statuses">clear</a>' : ''}</h4>
      ${GROUPS.map(([k, label, sts]) => `<label><b>${label}</b><span class="n">${forS.filter((x) => x.group === k).length}</span></label>
        ${sts.map((s) => { const n = forS.filter((x) => x.status === s).length;
          return `<label class="sub"><input type="checkbox" data-s="${s}" ${filter.statuses.has(s) ? 'checked' : ''}><span class="t-${s}">${s}</span><span class="n">${n || ''}</span></label>`; }).join('')}`).join('')}
      <h4>Consumers ${filter.consumers.size ? '<a data-clear="consumers">clear</a>' : ''}</h4>
      ${store.state.consumers.map((c) => `<label><input type="checkbox" data-c="${c.name}" ${filter.consumers.has(c.name) ? 'checked' : ''}>${c.name}
        ${conditions(c).slice(0, 1).map((x) => `<span class="badge t-${x.tone}" title="${x.why}">${x.label}</span>`).join('')}
        <span class="n">${forC.filter((x) => x.consumer === c.name).length}</span><span class="i" data-nav="consumer/${c.name}" title="Consumer details">ⓘ</span></label>`).join('')}`;
    this.shadowRoot.querySelectorAll('[data-s]').forEach((e) => e.onchange = () => filter.toggle('statuses', e.dataset.s));
    this.shadowRoot.querySelectorAll('[data-c]').forEach((e) => e.onchange = () => filter.toggle('consumers', e.dataset.c));
    this.shadowRoot.querySelectorAll('[data-clear]').forEach((e) => e.onclick = () => filter.clear(e.dataset.clear));
  }
});
const collapsed = new Set(['done']);
def('ve-list', class extends FEl {
  static css = rowCss + `
    h3 { position: sticky; top: 0; background: var(--bg); margin: 0; padding: 10px 10px 6px; font-size: 12px; text-transform: uppercase; letter-spacing: .05em;
         font-weight: 600; border-bottom: 1px solid var(--line); cursor: pointer; z-index: 1; }
    h3 .n { color: var(--fg-dim); font-weight: 400; } h3.attention { color: var(--bad); }`;
  render() {
    const xs = rows().filter((x) => filter.match(x));
    this.shadowRoot.innerHTML = GROUPS.map(([k, label]) => {
      const g = xs.filter((x) => x.group === k);
      if (!g.length) return '';
      const shut = collapsed.has(k);
      return `<h3 class="${k}" data-sec="${k}">${shut ? '▸' : '▾'} ${label} <span class="n">${g.length}</span></h3>${shut ? '' : g.map((x) => rowHtml(x)).join('')}`;
    }).join('') || '<div class="empty">Nothing matches.</div>';
    this.shadowRoot.querySelectorAll('[data-sec]').forEach((e) => e.onclick = () => { const k = e.dataset.sec; collapsed.has(k) ? collapsed.delete(k) : collapsed.add(k); this.render(); });
  }
});

// ---- F: grouped by Consumer, segmented state filter ----
def('vf-app', class extends HTMLElement {
  connectedCallback() {
    resetFilter();
    shell(this, `<div class="main"><vf-seg></vf-seg><vf-list data-list></vf-list></div>`, '');
  }
  disconnectedCallback() { unshell(this); }
});
def('vf-seg', class extends FEl {
  static css = `:host { position: sticky; top: 0; z-index: 1; background: var(--bg); padding: 10px; border-bottom: 1px solid var(--line); }
    .seg { display: inline-flex; border: 1px solid var(--line); border-radius: 6px; overflow: hidden; }
    .seg span { padding: 4px 12px; cursor: pointer; border-right: 1px solid var(--line); font-size: 12px; } .seg span:last-child { border: 0; }
    .seg span.on { background: var(--accent); color: var(--accent-fg); } .seg b { font-weight: 600; margin-left: 4px; }`;
  render() {
    const all = rows().filter((x) => filter.match(x, 'groups'));
    const cur = [...filter.groups][0] ?? '';
    this.shadowRoot.innerHTML = `<div class="seg"><span data-g="" class="${cur ? '' : 'on'}">All<b>${all.length}</b></span>
      ${GROUPS.map(([k, l]) => `<span data-g="${k}" class="${cur === k ? 'on' : ''}">${l}<b>${all.filter((x) => x.group === k).length}</b></span>`).join('')}</div>`;
    this.shadowRoot.querySelectorAll('[data-g]').forEach((e) => e.onclick = () => { filter.groups.clear(); filter.set('groups', e.dataset.g ? new Set([e.dataset.g]) : filter.groups); });
  }
});
def('vf-list', class extends FEl {
  static css = rowCss + `
    :host { --cons: 0px; }
    .ch { display: flex; gap: 10px; align-items: center; padding: 14px 10px 6px; border-bottom: 1px solid var(--line); }
    .ch .name { font-weight: 600; font-size: 14px; cursor: pointer; } .ch .meta { color: var(--fg-dim); font-size: 12px; }
    .ch.none { opacity: .6; padding-top: 8px; } .r { padding-left: 22px; } .r > span:nth-child(2) { display: none; }
    .r { grid-template-columns: 104px minmax(150px, 2fr) 70px minmax(0, 1fr) 34px auto; }
    button { white-space: nowrap; }`;
  render() {
    const xs = rows().filter((x) => filter.match(x));
    this.shadowRoot.innerHTML = store.state.consumers.filter((c) => !filter.consumers.size || filter.consumers.has(c.name)).map((c) => {
      const mine = xs.filter((x) => x.consumer === c.name);
      const live = store.state.runs.filter((r) => isLive(r) && r.consumer === c.name).length;
      return `<div class="ch ${mine.length ? '' : 'none'}"><span class="name" data-nav="consumer/${c.name}">${c.name}</span><gale-conditions consumer="${c.name}"></gale-conditions>
        <span class="meta">${c.repo} · <span class="mono">${c.prepared?.rev ?? 'unprepared'}</span> · ${live}/${c.cap} Runs · ${c.footprint} GiB</span>
        <span style="flex:1"></span><span class="meta">${mine.length} issues</span><gale-consumer-actions consumer="${c.name}"></gale-consumer-actions></div>
        ${mine.map((x) => rowHtml(x, { showConsumer: false })).join('')}`;
    }).join('');
  }
});
