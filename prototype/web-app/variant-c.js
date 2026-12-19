// PROTOTYPE: throwaway. Variant C, "Consumer swimlanes".
// The Consumer is the unit: one lane per Consumer with its live Runs as chips, recent outcomes and Queue counts.
// A lane expands in place to show its Queue and Runs. A Run opens in a right-hand drawer with a terminal log.
// Routes: #run=<id> (drawer). Lane expansion is local UI state.
import { El } from './components.js';
import { isLive, conditions } from './store.js';
import { tone } from './components.js';

const def = (n, c) => customElements.get(n) || customElements.define(n, c);
const open = new Set(['api']);

def('vc-app', class extends HTMLElement {
  connectedCallback() {
    this.innerHTML = `<style>
      vc-app { display: grid; grid-template-rows: auto 1fr; height: 100%; }
      vc-app header { display: flex; gap: 18px; align-items: center; padding: 12px 20px; border-bottom: 1px solid var(--line); }
      vc-app .logo { font-weight: 700; font-size: 16px; } vc-app gale-capacity { width: 340px; }
      vc-app .wrap { display: grid; grid-template-columns: 1fr auto; min-height: 0; }
      vc-app .lanes { overflow: auto; padding: 12px 20px 70px; }
      vc-app aside { width: 0; overflow: hidden; border-left: 1px solid var(--line); background: var(--panel); display: grid; grid-template-rows: auto 1fr; }
      vc-app aside.on { width: min(640px, 48vw); }
      vc-app aside gale-run-summary { padding: 12px 14px 0; }
      vc-app aside gale-log { padding-bottom: 50px; }
      vc-app button { font: inherit; border: 1px solid var(--line); background: var(--panel); color: var(--fg); padding: 3px 10px; border-radius: 4px; cursor: pointer; }
      vc-app .add { margin-top: 14px; border: 1px dashed var(--line); border-radius: 6px; padding: 10px 14px; }
      vc-app .add summary { cursor: pointer; color: var(--accent); }
      vc-app .side-actions { position: absolute; right: 12px; top: 64px; }
    </style>
    <header><span class="logo">gale</span><gale-capacity></gale-capacity><span style="flex:1"></span><gale-debug></gale-debug></header>
    <div class="wrap"><div class="lanes"><vc-lanes></vc-lanes>
      <details class="add"><summary>+ Add a Consumer</summary><gale-add-consumer></gale-add-consumer></details>
      <h3 style="font-size:11px;text-transform:uppercase;color:var(--fg-dim);font-weight:500;margin:22px 0 6px">Activity</h3><gale-activity limit="12"></gale-activity>
    </div><aside></aside></div>`;
    this.addEventListener('nav', (e) => {
      const [kind, arg] = e.detail.split('/');
      if (kind === 'run') location.hash = 'run=' + arg;
      if (kind === 'consumer') { open.add(arg); this.querySelector('details').open = false; this.querySelector('vc-lanes').render(); }
      if (kind === 'close') location.hash = '';
    });
    this._h = () => this.select();
    addEventListener('hashchange', this._h);
    this.select();
  }
  disconnectedCallback() { removeEventListener('hashchange', this._h); }
  select() {
    const id = (location.hash.match(/run=(\d+)/) ?? [])[1];
    const a = this.querySelector('aside');
    a.classList.toggle('on', !!id);
    a.innerHTML = id ? `<div><button style="float:right;margin:10px" onclick="location.hash=''">✕</button><gale-run-summary run-id="${id}"></gale-run-summary></div><gale-log run-id="${id}"></gale-log>` : '';
  }
});

def('vc-lanes', class extends El {
  static css = `
    .lane { border: 1px solid var(--line); border-radius: 7px; margin-bottom: 10px; background: var(--panel); }
    .top { display: grid; grid-template-columns: 22px 230px 1fr auto; gap: 12px; align-items: center; padding: 9px 12px; cursor: pointer; }
    .name { font-weight: 600; font-size: 14px; } .chev { color: var(--fg-dim); }
    .chips { display: flex; gap: 6px; flex-wrap: wrap; align-items: center; min-height: 28px; }
    .chip { border: 1px solid currentColor; border-radius: 5px; padding: 2px 7px; font: 11px var(--mono); cursor: pointer; background: color-mix(in srgb, currentColor 8%, transparent); }
    .chip span { color: var(--fg); }
    .hist { display: flex; gap: 2px; margin-left: 8px; } .hist i { width: 7px; height: 14px; border-radius: 2px; background: currentColor; opacity: .7; cursor: pointer; }
    .counts { display: flex; gap: 10px; font-size: 12px; } .counts b { font-weight: 600; }
    .body { display: grid; grid-template-columns: 1.2fr 1fr; gap: 16px; padding: 4px 12px 12px; border-top: 1px solid var(--line); }
    h4 { font-size: 11px; text-transform: uppercase; color: var(--fg-dim); font-weight: 500; margin: 10px 0 4px; }
    .lane.dead { opacity: .8; } .why { font-size: 11px; color: var(--fg-dim); }`;
  render() {
    this.shadowRoot.innerHTML = this.s.consumers.map((c) => {
      const live = this.s.runs.filter((r) => isLive(r) && r.consumer === c.name);
      const ended = this.s.runs.filter((r) => !isLive(r) && r.consumer === c.name).slice(0, 10);
      const qs = this.s.queue.filter((i) => i.consumer === c.name);
      const cnt = (s) => qs.filter((i) => i.status === s).length;
      const cs = conditions(c);
      return `<div class="lane ${cs.some((x) => x.tone === 'bad') ? 'dead' : ''}">
        <div class="top" data-toggle="${c.name}">
          <span class="chev">${open.has(c.name) ? '▾' : '▸'}</span>
          <div><div class="row"><span class="name">${c.name}</span><gale-conditions consumer="${c.name}"></gale-conditions></div>
            <div class="why">${c.repo} · <span class="mono">${c.prepared?.rev ?? 'unprepared'}</span> · ${c.footprint} GiB × ${live.length}/${c.cap}</div>
            ${cs.length ? `<div class="why">${cs[0].why}</div>` : ''}</div>
          <div class="chips">${live.map((r) => `<span class="chip t-${tone(r)}" data-nav="run/${r.id}">#${r.n} <span>${r.overlay ?? r.state}${r.phase && r.phase !== 'initial' ? ' ' + r.phase : ''}</span></span>`).join('') || '<span class="dim">idle</span>'}
            <span class="hist" title="last outcomes">${ended.map((r) => `<i class="t-${tone(r)}" data-nav="run/${r.id}" title="#${r.n} ${r.outcome ?? r.state}"></i>`).join('')}</span></div>
          <div class="counts"><span class="t-complete"><b>${cnt('eligible')}</b> eligible</span><span class="dim"><b>${cnt('blocked')}</b> blocked</span>
            <span class="t-warn"><b>${cnt('touch-gated')}</b> gated</span>${cnt('stranded') ? `<span class="t-bad"><b>${cnt('stranded')}</b> stranded</span>` : ''}
            ${cnt('recover') ? `<span class="t-gating"><b>${cnt('recover')}</b> recover</span>` : ''}
            <gale-consumer-actions consumer="${c.name}"></gale-consumer-actions></div>
        </div>
        ${open.has(c.name) ? `<div class="body"><div><h4>Queue</h4><gale-queue consumer="${c.name}"></gale-queue></div>
          <div><h4>Runs</h4><gale-runs-table consumer="${c.name}"></gale-runs-table></div></div>` : ''}
      </div>`;
    }).join('');
    this.shadowRoot.querySelectorAll('[data-toggle]').forEach((t) => t.onclick = (e) => {
      if (e.target.closest('[data-nav],gale-consumer-actions')) return;
      const n = t.dataset.toggle; open.has(n) ? open.delete(n) : open.add(n); this.render();
    });
  }
});
