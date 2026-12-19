// PROTOTYPE: throwaway. Variant A, "Sidebar + pages".
// A classic app shell: a sidebar of Consumers and hash-routed pages.
// Routes: #/runs (board) · #/consumer/<name>[/queue|runs] · #/run/<id> · #/host · #/add
import { El } from './components.js';
import { consumer, isLive, fmtAgo } from './store.js';
import { stateBadge, tone } from './components.js';

const def = (n, c) => customElements.get(n) || customElements.define(n, c);

def('va-app', class extends HTMLElement {
  connectedCallback() {
    this.innerHTML = `<style>
      va-app { display: grid; grid-template-columns: 230px 1fr; height: 100%; }
      va-app > main { overflow: auto; padding: 18px 24px 70px; }
      va-app h1 { font-size: 18px; margin: 0 0 12px; font-weight: 600; }
      va-app section { margin-bottom: 22px; } va-app h3 { font-size: 12px; text-transform: uppercase; letter-spacing: .05em; color: var(--fg-dim); margin: 0 0 6px; font-weight: 500; }
      va-app .tabs { display: flex; gap: 2px; border-bottom: 1px solid var(--line); margin: 12px 0; }
      va-app .tabs a { padding: 6px 12px; color: var(--fg-dim); text-decoration: none; border-bottom: 2px solid transparent; }
      va-app .tabs a.on { color: var(--fg); border-color: var(--accent); }
      va-app gale-log { height: 46vh; border: 1px solid var(--line); border-radius: 6px; overflow: hidden; }
    </style><va-nav></va-nav><main></main>`;
    this.main = this.querySelector('main');
    this.addEventListener('nav', (e) => (location.hash = '#/' + e.detail));
    this._h = () => this.route();
    addEventListener('hashchange', this._h);
    this.route();
  }
  disconnectedCallback() { removeEventListener('hashchange', this._h); }
  route() {
    const [page, arg, tab] = location.hash.replace(/^#\/?/, '').split('/');
    const m = this.main;
    if (page === 'run') {
      m.innerHTML = `<p><a href="#/runs">← Runs</a></p><gale-run-summary run-id="${arg}"></gale-run-summary><gale-log run-id="${arg}"></gale-log>`;
    } else if (page === 'consumer' && consumer(arg)) {
      const t = tab ?? 'queue';
      m.innerHTML = `<va-consumer-head consumer="${arg}"></va-consumer-head>
        <nav class="tabs">${['queue', 'runs', 'settings'].map((x) => `<a href="#/consumer/${arg}/${x}" class="${x === t ? 'on' : ''}">${x[0].toUpperCase() + x.slice(1)}</a>`).join('')}</nav>
        ${t === 'queue' ? `<gale-queue consumer="${arg}"></gale-queue>` : ''}
        ${t === 'runs' ? `<gale-runs-table consumer="${arg}"></gale-runs-table>` : ''}
        ${t === 'settings' ? `<p class="dim">Flake path, max concurrent Runs, per-Consumer Secrets (write-only), remove Consumer. Not prototyped.</p>` : ''}`;
    } else if (page === 'host') {
      m.innerHTML = `<h1>Host: local</h1><section><h3>Capacity</h3><gale-capacity variant="strip"></gale-capacity></section>
        <section><h3>Admission order (every Queue)</h3><gale-queue></gale-queue></section>
        <section><h3>Activity</h3><gale-activity limit="30"></gale-activity></section>`;
    } else if (page === 'add') {
      m.innerHTML = `<h1>Add Consumer</h1><gale-add-consumer></gale-add-consumer>`;
    } else {
      m.innerHTML = `<h1>Runs</h1><va-board></va-board>`;
    }
    this.querySelector('va-nav').render();
  }
});

def('va-nav', class extends El {
  static css = `
    :host { border-right: 1px solid var(--line); background: var(--panel); padding: 14px 10px; overflow: auto; }
    .logo { font-weight: 700; font-size: 16px; padding: 0 8px 10px; letter-spacing: -.02em; }
    a { display: flex; align-items: center; gap: 6px; padding: 5px 8px; border-radius: 5px; color: var(--fg); }
    a.on { background: color-mix(in srgb, var(--accent) 14%, transparent); }
    a .n { margin-left: auto; font-size: 11px; color: var(--fg-dim); }
    .h { font-size: 11px; text-transform: uppercase; letter-spacing: .05em; color: var(--fg-dim); padding: 14px 8px 4px; }
    .dot { width: 7px; height: 7px; border-radius: 50%; background: var(--good); flex: none; }
    .dot.bad { background: var(--bad); } .dot.warn { background: var(--warn); } .dot.info { background: var(--info); }
    gale-capacity { padding: 4px 8px 8px; } gale-debug { padding: 12px 8px; }`;
  render() {
    const h = location.hash;
    const on = (p) => (h.startsWith('#/' + p) ? 'on' : '');
    const live = this.s.runs.filter(isLive).length;
    this.shadowRoot.innerHTML = `<div class="logo">gale</div>
      <gale-capacity></gale-capacity>
      <a href="#/runs" class="${on('runs') || (h.length < 3 ? 'on' : '')}">Runs <span class="n">${live} live</span></a>
      <a href="#/host" class="${on('host')}">Host &amp; admission</a>
      <div class="h">Consumers</div>
      ${this.s.consumers.map((c) => {
        const n = this.s.runs.filter((r) => isLive(r) && r.consumer === c.name).length;
        const q = this.s.queue.filter((i) => i.consumer === c.name).length;
        const t = c.unreachable || c.secretsUnavailable || c.unhealthy ? 'bad' : c.paused || c.fallback ? 'warn' : c.prepare === 'preparing' ? 'info' : '';
        return `<a href="#/consumer/${c.name}" class="${on('consumer/' + c.name)}"><span class="dot ${t}"></span>${c.name}<span class="n">${n} · ${q}q</span></a>`;
      }).join('')}
      <a href="#/add" class="${on('add')}">+ Add Consumer</a>
      <gale-debug></gale-debug>`;
  }
});

def('va-consumer-head', class extends El {
  static css = `h1 { font-size: 18px; margin: 0 0 6px; font-weight: 600; } dl { display: flex; gap: 22px; margin: 8px 0 0; } dt { font-size: 11px; color: var(--fg-dim); } dd { margin: 0; }`;
  render() {
    const c = consumer(this.getAttribute('consumer'));
    const live = this.s.runs.filter((r) => isLive(r) && r.consumer === c.name).length;
    this.shadowRoot.innerHTML = `<div class="row"><h1>${c.name}</h1><span class="dim">${c.repo}</span>
      <gale-conditions consumer="${c.name}"></gale-conditions><span style="flex:1"></span><gale-consumer-actions consumer="${c.name}"></gale-consumer-actions></div>
      <dl><div><dt>Prepared revision</dt><dd class="mono">${c.prepared?.rev ?? 'none'}${c.tip !== c.prepared?.rev ? ` <span class="dim">(tip ${c.tip})</span>` : ''}</dd></div>
        <div><dt>Flake path</dt><dd class="mono">${c.flakePath}</dd></div>
        <div><dt>Footprint</dt><dd>${c.footprint} GiB</dd></div>
        <div><dt>Runs</dt><dd>${live} / ${c.cap}</dd></div></dl>`;
  }
});

// Kanban across every Consumer, one column per Run state.
def('va-board', class extends El {
  static css = `
    .cols { display: grid; grid-template-columns: repeat(4, minmax(200px, 1fr)); gap: 12px; }
    .col h3 { font-size: 12px; text-transform: uppercase; letter-spacing: .05em; color: var(--fg-dim); margin: 0 0 6px; font-weight: 500; }
    .card { background: var(--panel); border: 1px solid var(--line); border-left: 3px solid currentColor; border-radius: 5px; padding: 7px 9px; margin-bottom: 8px; cursor: pointer; }
    .card .t { color: var(--fg); } .card .meta { display: flex; justify-content: space-between; margin-top: 4px; }`;
  render() {
    const cols = [
      ['Starting', (r) => r.state === 'starting'], ['Running', (r) => r.state === 'running'],
      ['Gating', (r) => r.state === 'gating'], ['Ended', (r) => !isLive(r)],
    ];
    this.shadowRoot.innerHTML = `<div class="cols">${cols.map(([name, f]) => {
      const rs = this.s.runs.filter(f).slice(0, 12);
      return `<div class="col"><h3>${name} · ${rs.length}</h3>${rs.map((r) => `
        <div class="card t-${tone(r)}" data-nav="run/${r.id}">
          <div class="t"><span class="mono dim">${r.consumer}#${r.n}</span> ${r.title}</div>
          <div class="meta"><span>${stateBadge(r)} <span class="kind">${r.kind}</span></span><span class="dim">${fmtAgo(r.started)}</span></div>
          ${r.reason ? `<div class="dim">${r.reason}</div>` : ''}
          <div style="margin-top:4px"><gale-run-controls run-id="${r.id}"></gale-run-controls></div>
        </div>`).join('')}</div>`;
    }).join('')}</div>`;
  }
});
