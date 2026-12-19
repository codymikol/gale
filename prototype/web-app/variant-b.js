// PROTOTYPE: throwaway. Variant B, "One-screen cockpit".
// No pages. Everything is on one screen: Capacity strip on top, every Run on the left, every Queue merged
// in admission order on the right, and the selected Run docked at the bottom like devtools.
// Consumers are managed in a modal. The only route is #run=<id>.
import { El } from './components.js';
import { consumer, isLive } from './store.js';

const def = (n, c) => customElements.get(n) || customElements.define(n, c);

def('vb-app', class extends HTMLElement {
  connectedCallback() {
    this.innerHTML = `<style>
      vb-app { display: grid; height: 100%; grid-template-rows: auto 1fr auto; }
      vb-app header { display: grid; grid-template-columns: auto 1fr auto auto; gap: 16px; align-items: center; padding: 10px 16px; border-bottom: 1px solid var(--line); background: var(--panel); }
      vb-app .logo { font-weight: 700; font-size: 16px; }
      vb-app .body { display: grid; grid-template-columns: 1.3fr 1fr; min-height: 0; }
      vb-app .pane { overflow: auto; padding: 10px 14px; min-height: 0; }
      vb-app .pane + .pane { border-left: 1px solid var(--line); }
      vb-app h3 { font-size: 11px; text-transform: uppercase; letter-spacing: .05em; color: var(--fg-dim); margin: 4px 0 6px; font-weight: 500; display: flex; gap: 8px; align-items: center; }
      vb-app h3 button { font-size: 11px; text-transform: none; letter-spacing: 0; }
      vb-app .dock { border-top: 2px solid var(--line); height: 38vh; display: grid; grid-template-columns: 360px 1fr; background: var(--panel); padding-bottom: 50px; }
      vb-app .dock[hidden] { display: none; } vb-app .dock gale-run-summary { padding: 10px 14px; overflow: auto; }
      vb-app .dock .x { position: absolute; right: 10px; margin-top: 4px; }
      vb-app dialog { width: min(900px, 92vw); background: var(--bg); color: var(--fg); border: 1px solid var(--line); border-radius: 8px; padding: 16px; }
      vb-app dialog::backdrop { background: rgba(0,0,0,.4); }
      vb-app button { font: inherit; border: 1px solid var(--line); background: var(--panel); color: var(--fg); padding: 3px 10px; border-radius: 4px; cursor: pointer; }
    </style>
    <header><span class="logo">gale</span><gale-capacity variant="strip"></gale-capacity>
      <button class="consumers">Consumers…</button><gale-debug></gale-debug></header>
    <div class="body">
      <div class="pane"><h3>Runs <button data-f="live">live</button><button data-f="ended">ended</button><button data-f="">all</button></h3><gale-runs-table filter="live"></gale-runs-table></div>
      <div class="pane"><h3>Admission order: every Queue</h3><gale-queue></gale-queue><h3 style="margin-top:16px">Activity</h3><gale-activity limit="10"></gale-activity></div>
    </div>
    <div class="dock" hidden></div>
    <dialog><vb-consumers></vb-consumers><h3 style="margin-top:18px">Add Consumer</h3><gale-add-consumer></gale-add-consumer>
      <p><button class="close">Close</button></p></dialog>`;
    const dlg = this.querySelector('dialog');
    this.querySelector('.consumers').onclick = () => dlg.showModal();
    this.querySelector('.close').onclick = () => dlg.close();
    this.querySelectorAll('[data-f]').forEach((b) => b.onclick = () => this.querySelector('gale-runs-table').setAttribute('filter', b.dataset.f));
    this.addEventListener('nav', (e) => {
      const [kind, arg] = e.detail.split('/');
      if (kind === 'run') { location.hash = 'run=' + arg; dlg.close(); }
      if (kind === 'consumer') { dlg.showModal(); dlg.querySelector('vb-consumers').setAttribute('focus', arg); }
    });
    this._h = () => this.select();
    addEventListener('hashchange', this._h);
    this.select();
  }
  disconnectedCallback() { removeEventListener('hashchange', this._h); }
  select() {
    const id = (location.hash.match(/run=(\d+)/) ?? [])[1];
    const dock = this.querySelector('.dock');
    this.querySelector('gale-runs-table').setAttribute('selected', id ?? '');
    dock.hidden = !id;
    dock.innerHTML = id ? `<gale-run-summary run-id="${id}"></gale-run-summary><gale-log run-id="${id}"></gale-log>` : '';
  }
});

def('vb-consumers', class extends El {
  static css = `tr.focus td { background: color-mix(in srgb, var(--accent) 12%, transparent); }`;
  static get observedAttributes() { return ['focus']; }
  attributeChangedCallback() { if (this.shadowRoot) this.render(); }
  render() {
    const f = this.getAttribute('focus');
    this.shadowRoot.innerHTML = `<table><tr><th>Consumer</th><th>Repo</th><th>Conditions</th><th>Prepared</th><th>Footprint</th><th>Runs</th><th>Queue</th><th></th></tr>
      ${this.s.consumers.map((c) => {
        const live = this.s.runs.filter((r) => isLive(r) && r.consumer === c.name).length;
        const qs = this.s.queue.filter((i) => i.consumer === c.name);
        return `<tr class="${c.name === f ? 'focus' : ''}"><td><b>${c.name}</b></td><td class="dim">${c.repo}<br><span class="mono">${c.flakePath}</span></td>
          <td><gale-conditions consumer="${c.name}"></gale-conditions></td>
          <td class="mono">${c.prepared?.rev ?? '-'}</td><td>${c.footprint} GiB</td><td>${live}/${c.cap}</td>
          <td class="dim">${qs.filter((i) => i.status === 'eligible').length} eligible · ${qs.length} total</td>
          <td><gale-consumer-actions consumer="${c.name}"></gale-consumer-actions></td></tr>`;
      }).join('')}</table>`;
  }
});
