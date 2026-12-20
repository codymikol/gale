// PROTOTYPE: throwaway. Variants G, H and I: three looks for F's layout (issue list grouped by Consumer,
// segmented state filter, right-hand panel). Same markup, three themes. Each theme has its own token set,
// one stylesheet adopted into every shadow root, and a few theme-specific marks (status marker, Capacity).
//   G Signal flags · H Ledger · I Night watch
// Panel routes: #issue=<consumer>/<n>[&run=<id>] · #consumer=<name> · #add
import { store, isLive, consumer, conditions, capacity, fmtAgo, dispatch, controlsFor, run, openLog, closeLog } from './store.js';
import { rows, filter, GROUPS } from './lists.js';

const def = (n, c) => customElements.get(n) || customElements.define(n, c);
let THEME = 'G';

// ---------- words ----------
const STATUS = {
  starting: 'Starting', running: 'Running', gating: 'At the merge gate', stopping: 'Stopping, then settling', cancelling: 'Cancelling',
  eligible: 'Ready', recover: 'Ready to recover', 'touch-gated': 'Touch-gated', blocked: 'Blocked', stranded: 'Stranded',
  failed: 'Failed', 'startup-failed': 'Startup failure', ambiguous: 'Ambiguous spec', recoverable: 'Recoverable', lost: 'Lost',
  complete: 'Complete', declined: 'Declined', cancelled: 'Cancelled',
};
const statusLine = (x) => {
  const s = STATUS[x.status] ?? x.status;
  const why = x.status === 'running' && x.why ? x.why.replace('initial', 'first pass').replace('fix-pass-', 'fix pass ') : x.why;
  return why ? `${s}: ${why.replace(/^ · /, '')}` : s;
};
const condSentence = (c) => conditions(c).map((k) => ({
  unreachable: 'gale’s GitHub token can’t see this repo.',
  secrets: `Can’t resolve its Secrets. ${k.why}`,
  unhealthy: 'Stopped after two Startup failures in a row.',
  paused: 'Paused by you.',
  preparing: `Preparing ${c.tip}.`,
  fallback: `Tip ${c.tip} failed to Prepare, so Runs use ${c.prepared?.rev}.`,
  unprepared: 'Nothing can launch until a revision Prepares.',
}[k.key] ?? k.why));
const ACT = { stop: 'Stop', cancel: 'Cancel', kill: 'Force kill', retry: 'Retry', recover: 'Recover' };
const buttonsFor = (x) => {
  if (x.status === 'eligible' && !x.item?.runNext) return `<button data-act="runNext" data-consumer="${x.consumer}" data-n="${x.n}">Run next</button>`;
  if (!x.run || (x.item && !isLive(x.run))) return '';
  return controlsFor(x.run).map((a) => `<button data-act="${a}" data-id="${x.run.id}" class="${['cancel', 'kill'].includes(a) ? 'danger' : ''}">${ACT[a]}</button>`).join('');
};

// ---------- theme-specific marks ----------
const MARK = {
  G: (g) => `<svg class="mark" viewBox="0 0 16 14" width="16" height="14" aria-hidden="true"><path d="M2 0.5v13" stroke="var(--ink)" stroke-width="1.2"/>
    <path d="M2.6 1.2 L15 4.6 L2.6 8 Z" fill="${g === 'queued' || g === 'done' ? 'none' : 'var(--c)'}" stroke="var(--c)" stroke-width="1.2"/></svg>`,
  H: (g) => `<span class="mark ${g}"></span>`,
  I: (g) => `<span class="mark ${g}"></span>`,
};
const CONSUMER_HUES = ['#5EC8E5', '#B49CFF', '#8BD17C', '#F2C55C', '#FF9DB8', '#7FE0C2', '#E8A1FF'];
const CAP = {
  G(k) {
    const pct = (g) => (g / k.total) * 100;
    let x = 0;
    const segs = k.runs.map((r) => { const s = `<a class="seg" data-open="issue=${r.consumer}/${r.label.split('#')[1]}" style="left:${pct(x)}%;width:${pct(r.gib)}%" title="${r.label}, ${r.gib} GiB"><span>${r.label}</span></a>`; x += r.gib; return s; }).join('');
    const prep = k.prepares ? `<span class="seg prep" style="left:${pct(x)}%;width:${pct(k.prepares)}%" title="Prepare reservation, 2 GiB"></span>` : '';
    const ticks = Array.from({ length: Math.floor(k.total) + 1 }, (_, i) => `<i style="left:${pct(i)}%" class="${i % 4 === 0 ? 'big' : ''}"></i>`).join('');
    return `<div class="gauge"><div class="segs">${segs}${prep}</div><div class="ticks">${ticks}</div></div>
      <div class="capnote"><b class="tnum">${k.used.toFixed(0)}</b> of <span class="tnum">${k.total.toFixed(0)}</span> GiB in use</div>`;
  },
  H(k) {
    return `<p class="capline">${k.runs.length} ${k.runs.length === 1 ? 'Run is' : 'Runs are'} using <b class="tnum">${k.used.toFixed(0)}</b> of <span class="tnum">${k.total.toFixed(0)}</span> GiB${k.prepares ? ', and Prepare holds 2' : ''}.</p>
      <div class="hair"><span style="width:${(k.used / k.total) * 100}%"></span></div>`;
  },
  I(k) {
    const names = store.state.consumers.map((c) => c.name);
    const cells = [];
    for (const r of k.runs) for (let i = 0; i < r.gib; i++) cells.push(`<a class="cell" data-open="issue=${r.consumer}/${r.label.split('#')[1]}" title="${r.label}, ${r.gib} GiB" style="--h:${CONSUMER_HUES[names.indexOf(r.consumer) % CONSUMER_HUES.length]}"></a>`);
    for (let i = 0; i < k.prepares; i++) cells.push(`<span class="cell prep" title="Prepare reservation"></span>`);
    while (cells.length < Math.floor(k.total)) cells.push(`<span class="cell"></span>`);
    return `<div class="cells">${cells.join('')}</div><div class="capnote tnum">${k.used.toFixed(0)}/${k.total.toFixed(0)} GiB</div>`;
  },
};

// ---------- themes ----------
const FONTS = 'https://fonts.googleapis.com/css2?family=Barlow:wght@400;500;600&family=Barlow+Condensed:wght@500;600;700&family=Bricolage+Grotesque:opsz,wght@12..96,500;12..96,700&family=Geist:wght@400;500;600&family=Figtree:wght@400;500;600;700&family=JetBrains+Mono:wght@400;500&display=swap';
if (!document.querySelector(`link[href="${FONTS}"]`)) document.head.insertAdjacentHTML('beforeend', `<link rel="stylesheet" href="${FONTS}">`);

const shared = `
  :host { display: block; font-family: var(--font); color: var(--ink); }
  * { box-sizing: border-box; }
  button { font: inherit; cursor: pointer; }
  a { color: inherit; text-decoration: none; cursor: pointer; }
  .tnum { font-variant-numeric: tabular-nums; }
  .g-attention { --c: var(--attention); } .g-live { --c: var(--live); } .g-queued { --c: var(--queued); }
  .g-waiting { --c: var(--waiting); } .g-done { --c: var(--done); }
  :focus-visible { outline: 2px solid var(--focus, var(--live)); outline-offset: 2px; }
  @media (prefers-reduced-motion: reduce) { * { animation: none !important; transition: none !important; } }
`;

const THEMES = {
  // G: Signal flags. Sea-fog paper, navy ink, signal-flag colours, condensed signage type.
  G: {
    vars: { '--bg': '#E6ECEE', '--surface': '#F6F8F9', '--ink': '#13232E', '--muted': '#5A6E7A', '--line': '#C9D4D9',
      '--live': '#1D6A8A', '--attention': '#C8102E', '--queued': '#2C7A4B', '--waiting': '#C99700', '--done': '#8D9DA6',
      '--font': '"Barlow", system-ui, sans-serif', '--display': '"Barlow Condensed", "Barlow", sans-serif', '--mono': '"JetBrains Mono", monospace',
      '--log-bg': '#13232E', '--log-ink': '#D6E1E6' },
    css: `
      .app { background: var(--bg); }
      .header { display: grid; grid-template-columns: auto minmax(280px, 520px) 1fr auto; gap: 28px; align-items: end; padding: 14px 24px 12px; background: var(--ink); color: var(--surface); }
      .wordmark { font: 700 26px/1 var(--display); letter-spacing: .01em; display: flex; gap: 8px; align-items: center; }
      .wordmark svg path { fill: var(--attention); }
      .header input { justify-self: end; width: 260px; background: transparent; border: 0; border-bottom: 1.5px solid #4C6372; color: var(--surface); padding: 6px 2px; font: inherit; }
      .header input::placeholder { color: #8DA2AE; }
      .header .add { background: var(--surface); color: var(--ink); border: 0; padding: 7px 14px; font-weight: 600; border-radius: 2px; }
      .gauge { position: relative; height: 34px; }
      .segs { position: absolute; inset: 0 0 10px; }
      .seg { position: absolute; top: 0; bottom: 0; background: #2F7FA3; border-right: 2px solid var(--ink); overflow: hidden; }
      .seg span { font: 600 11px/24px var(--display); padding: 0 5px; color: #fff; white-space: nowrap; }
      .seg:nth-child(2n) { background: #286F8F; }
      .seg.prep { background: repeating-linear-gradient(-45deg, #C99700 0 3px, transparent 3px 7px); }
      .ticks { position: absolute; left: 0; right: 0; bottom: 0; height: 10px; border-top: 1.5px solid #8DA2AE; }
      .ticks i { position: absolute; top: 0; width: 1px; height: 4px; background: #8DA2AE; } .ticks i.big { height: 8px; }
      .capnote { font-size: 12px; color: #A9BBC4; margin-top: 3px; } .capnote b { color: var(--surface); font-size: 14px; }
      .filter { display: flex; gap: 22px; padding: 12px 24px 0; border-bottom: 1px solid var(--line); background: var(--bg); position: sticky; top: 0; z-index: 2; }
      .filter button { background: none; border: 0; padding: 6px 0 9px; color: var(--muted); border-bottom: 3px solid transparent; font: 600 15px var(--display); letter-spacing: .02em; }
      .filter button.on { color: var(--ink); border-color: var(--c, var(--ink)); }
      .filter .n { font: 500 12px var(--font); margin-left: 5px; color: var(--muted); }
      .consumer { margin: 18px 24px 0; }
      .ch { display: flex; align-items: baseline; gap: 14px; padding-bottom: 6px; border-bottom: 2px solid var(--ink); }
      .ch .name { font: 700 22px/1 var(--display); }
      .ch .facts { display: flex; gap: 14px; color: var(--muted); font-size: 12.5px; }
      .ch .spacer { flex: 1; }
      .ch .cond { color: var(--attention); font-weight: 500; font-size: 13px; }
      .ch.quiet .cond { color: var(--waiting); }
      .ch button { background: none; border: 1.5px solid var(--ink); padding: 2px 10px; font-weight: 600; border-radius: 2px; }
      .row { display: grid; grid-template-columns: 22px 1fr auto auto; gap: 12px; align-items: center; padding: 9px 8px; border-bottom: 1px solid var(--line); background: var(--surface); }
      .row:hover { background: #fff; } .row.sel { background: #fff; box-shadow: inset 4px 0 0 var(--ink); }
      .title { font-weight: 500; font-size: 14px; } .num { color: var(--muted); font-variant-numeric: tabular-nums; margin-right: 4px; }
      .why { font-size: 12.5px; color: var(--muted); margin-top: 1px; } .why b { color: var(--c); font-weight: 600; }
      .meta { display: flex; gap: 12px; color: var(--muted); font-size: 12px; text-align: right; }
      .ctl { display: flex; gap: 6px; }
      .ctl button, .panel button { background: var(--surface); border: 1.5px solid var(--ink); color: var(--ink); padding: 3px 10px; font-weight: 600; font-size: 12.5px; border-radius: 2px; }
      .ctl button.danger, .panel button.danger { border-color: var(--attention); color: var(--attention); }
      .empty-c { padding: 8px; color: var(--muted); font-size: 12.5px; }
      .panel { background: var(--surface); border-left: 2px solid var(--ink); }
      .ph { padding: 18px 22px 14px; }
      .ph .num { font: 600 15px var(--display); } .ph h2 { font: 700 24px/1.1 var(--display); margin: 2px 0 10px; }
      .ph .status { display: flex; gap: 8px; align-items: center; font-weight: 500; }
      dl.facts { display: grid; grid-template-columns: repeat(4, auto); gap: 2px 18px; margin: 14px 0 0; font-size: 12.5px; }
      dl.facts dt { color: var(--muted); } dl.facts dd { margin: 0 0 6px; font-weight: 500; }
      .close { position: absolute; right: 14px; top: 14px; background: none !important; border: 0 !important; font-size: 18px; }
      .log { background: var(--log-bg); color: var(--log-ink); }
      .logbar { display: flex; gap: 16px; padding: 8px 22px; background: #0E1B24; color: #8DA2AE; font-size: 12px; }
      .logbar label { display: flex; gap: 5px; align-items: center; }
      .line { padding: 1px 22px 1px 18px; border-left: 3px solid transparent; font: 12px/1.6 var(--mono); }
      .line.report { border-color: var(--waiting); color: #F1D88A; } .line.pass { border-color: #2F7FA3; color: #9FD3EA; }
      .earlier a { text-decoration: underline; }
      form label { display: grid; gap: 4px; font-weight: 500; margin-bottom: 12px; }
      form input { font: inherit; padding: 7px 8px; border: 1.5px solid var(--line); background: #fff; border-radius: 2px; }
      form .go { background: var(--ink) !important; color: var(--surface) !important; padding: 7px 16px !important; }
    `,
  },
  // H: Ledger. Cool white, typographic, colour only as status dots, conditions in prose.
  H: {
    vars: { '--bg': '#FCFCFD', '--surface': '#FFFFFF', '--ink': '#1C1F24', '--muted': '#71767E', '--line': '#E8EAED',
      '--live': '#2563EB', '--attention': '#D92D20', '--queued': '#12B76A', '--waiting': '#E8A317', '--done': '#B0B5BC',
      '--font': '"Geist", system-ui, sans-serif', '--display': '"Bricolage Grotesque", "Geist", sans-serif', '--mono': '"JetBrains Mono", monospace',
      '--log-bg': '#F6F7F9', '--log-ink': '#2B2F36',
      '--sel': '#F3F5F8', '--cond-quiet': '#9A6B00', '--on-ink': '#FFFFFF', '--shadow': 'rgba(20, 30, 50, .18)',
      '--log-report': '#7A4CC2', '--log-pass': '#2563EB' },
    css: `
      .app { background: var(--bg); }
      .header { display: grid; grid-template-columns: auto 1fr auto auto auto; gap: 24px; align-items: center; padding: 18px 40px 16px; }
      .wordmark { font: 700 22px/1 var(--display); letter-spacing: -.03em; }
      .wordmark svg { display: none; }
      .capline { margin: 0; font-size: 14px; color: var(--muted); } .capline b { color: var(--ink); font-weight: 600; }
      .hair { height: 2px; background: var(--line); margin-top: 6px; max-width: 420px; } .hair span { display: block; height: 100%; background: var(--ink); transition: width .6s; }
      .header input { width: 240px; border: 1px solid var(--line); border-radius: 8px; padding: 7px 10px; font: inherit; background: var(--surface); }
      .header .add { background: var(--ink); color: var(--on-ink); border: 0; border-radius: 8px; padding: 8px 14px; font-weight: 500; }
      .header input { color: var(--ink); }
      .mode { display: inline-flex; border: 1px solid var(--line); border-radius: 8px; padding: 2px; gap: 2px; }
      .mode button { background: none; border: 0; border-radius: 6px; padding: 4px 10px; color: var(--muted); font-size: 13px; }
      .mode button[aria-checked=true] { background: var(--sel); color: var(--ink); }
      .filter { display: flex; gap: 26px; padding: 6px 40px 0; position: sticky; top: 0; background: var(--bg); z-index: 2; border-bottom: 1px solid var(--line); }
      .filter button { background: none; border: 0; padding: 8px 0 10px; color: var(--muted); font-size: 14px; border-bottom: 2px solid transparent; }
      .filter button.on { color: var(--ink); border-color: var(--ink); font-weight: 500; }
      .filter .n { font-size: 11px; vertical-align: super; margin-left: 2px; }
      .consumer { margin: 34px 40px 0; }
      .ch { display: grid; grid-template-columns: auto 1fr auto; gap: 4px 20px; align-items: baseline; margin-bottom: 8px; }
      .ch .name { font: 700 34px/1 var(--display); letter-spacing: -.035em; }
      .ch .facts { display: flex; gap: 16px; color: var(--muted); font-size: 13px; }
      .ch .spacer { display: none; }
      .ch .cond { grid-column: 1 / -1; color: var(--attention); font-size: 14px; }
      .ch.quiet .cond { color: var(--cond-quiet); }
      .ch button { background: none; border: 1px solid var(--line); border-radius: 8px; padding: 4px 12px; color: var(--ink); }
      .row { display: grid; grid-template-columns: 14px 1fr auto auto; gap: 14px; align-items: center; padding: 11px 4px; border-top: 1px solid var(--line); }
      .row:hover .title { text-decoration: underline; text-decoration-color: var(--line); text-underline-offset: 3px; }
      .row.sel { background: var(--sel); margin: 0 -12px; padding: 11px 16px; border-radius: 10px; border-color: transparent; }
      .mark { width: 8px; height: 8px; border-radius: 50%; background: var(--c); display: block; justify-self: center; }
      .mark.waiting, .mark.queued { background: none; box-shadow: inset 0 0 0 1.5px var(--c); }
      .title { font-size: 15px; } .num { color: var(--muted); margin-right: 6px; font-variant-numeric: tabular-nums; }
      .why { font-size: 13px; color: var(--muted); margin-top: 2px; } .why b { color: var(--ink); font-weight: 500; }
      .g-attention .why b { color: var(--attention); }
      .meta { display: flex; gap: 14px; color: var(--muted); font-size: 12.5px; }
      .ctl { display: flex; gap: 6px; }
      .ctl button, .panel button { background: var(--surface); border: 1px solid var(--line); border-radius: 8px; padding: 4px 11px; font-size: 13px; color: var(--ink); }
      .ctl button:hover, .panel button:hover { border-color: var(--ink); }
      .ctl button.danger, .panel button.danger { color: var(--attention); }
      .empty-c { padding: 10px 4px; color: var(--muted); border-top: 1px solid var(--line); font-size: 13px; }
      .panel { background: var(--surface); box-shadow: -1px 0 0 var(--line), -24px 0 48px -24px var(--shadow); }
      .ph { padding: 26px 30px 18px; }
      .ph .num { color: var(--muted); font-size: 14px; } .ph h2 { font: 700 26px/1.15 var(--display); letter-spacing: -.025em; margin: 4px 0 12px; }
      .ph .status { display: flex; gap: 10px; align-items: center; font-size: 14px; }
      dl.facts { display: grid; grid-template-columns: max-content 1fr; gap: 6px 22px; margin: 18px 0 0; font-size: 13.5px; }
      dl.facts dt { color: var(--muted); } dl.facts dd { margin: 0; }
      .close { position: absolute; right: 18px; top: 18px; border: 0 !important; font-size: 18px; color: var(--muted) !important; }
      .log { background: var(--log-bg); color: var(--log-ink); border-top: 1px solid var(--line); }
      .logbar { display: flex; gap: 16px; padding: 10px 30px; color: var(--muted); font-size: 12.5px; border-bottom: 1px solid var(--line); }
      .logbar label { display: flex; gap: 5px; align-items: center; }
      .line { padding: 1px 30px; font: 12px/1.7 var(--mono); } .line.report { color: var(--log-report); } .line.pass { color: var(--log-pass); }
      form label { display: grid; gap: 5px; margin-bottom: 14px; font-size: 14px; }
      form input { font: inherit; padding: 8px 10px; border: 1px solid var(--line); border-radius: 8px; }
      form .go { background: var(--ink) !important; color: var(--on-ink) !important; border-color: var(--ink) !important; }
      form input { background: var(--bg); color: var(--ink); }
    `,
  },
  // I: Night watch. Navy, memory-cell Capacity, one pulse for live Runs, the log merges into the panel.
  I: {
    vars: { '--bg': '#121A26', '--surface': '#18212F', '--ink': '#DCE3EC', '--muted': '#8394A8', '--line': '#243044',
      '--live': '#5EC8E5', '--attention': '#FF5D6C', '--queued': '#8BD17C', '--waiting': '#F2C55C', '--done': '#4F5E73',
      '--font': '"Figtree", system-ui, sans-serif', '--display': '"Figtree", sans-serif', '--mono': '"JetBrains Mono", monospace',
      '--log-bg': '#0F1620', '--log-ink': '#C3CEDB', '--focus': '#F2C55C' },
    css: `
      .app { background: var(--bg); color-scheme: dark; }
      .header { display: grid; grid-template-columns: auto minmax(300px, 560px) 1fr auto; gap: 28px; align-items: center; padding: 14px 24px; border-bottom: 1px solid var(--line); }
      .wordmark { font: 700 20px/1 var(--display); letter-spacing: -.02em; display: flex; gap: 8px; align-items: center; }
      .wordmark svg path { fill: var(--live); }
      .cells { display: grid; grid-template-columns: repeat(31, 1fr); gap: 3px; }
      .cell { height: 16px; border-radius: 3px; background: var(--line); display: block; }
      a.cell { background: var(--h); } a.cell:hover { filter: brightness(1.25); }
      .cell.prep { background: repeating-linear-gradient(-45deg, var(--waiting) 0 2px, transparent 2px 5px); }
      .capnote { font-size: 12px; color: var(--muted); margin-top: 5px; }
      .header input { justify-self: end; width: 260px; background: var(--surface); border: 1px solid var(--line); border-radius: 8px; color: var(--ink); padding: 7px 10px; font: inherit; }
      .header .add { background: var(--live); color: #0D2630; border: 0; border-radius: 8px; padding: 8px 14px; font-weight: 600; }
      .filter { display: flex; gap: 6px; padding: 12px 24px; position: sticky; top: 0; z-index: 2; background: var(--bg); }
      .filter button { background: none; border: 1px solid transparent; border-radius: 999px; padding: 5px 13px; color: var(--muted); font-weight: 500; }
      .filter button:hover { color: var(--ink); }
      .filter button.on { background: var(--surface); border-color: var(--line); color: var(--ink); }
      .filter .n { margin-left: 6px; color: var(--c, var(--muted)); font-weight: 600; }
      .consumer { margin: 6px 16px 18px; background: var(--surface); border-radius: 12px; overflow: hidden; }
      .ch { display: flex; align-items: center; gap: 14px; padding: 12px 16px; }
      .ch .name { font-weight: 700; font-size: 16px; }
      .ch .facts { display: flex; gap: 14px; color: var(--muted); font-size: 12.5px; }
      .ch .spacer { flex: 1; }
      .ch .cond { color: var(--attention); font-size: 13px; }
      .ch.quiet .cond { color: var(--waiting); }
      .ch button { background: none; border: 1px solid var(--line); border-radius: 8px; padding: 4px 11px; color: var(--ink); }
      .row { display: grid; grid-template-columns: 10px 1fr auto auto; gap: 14px; align-items: center; padding: 10px 16px; border-top: 1px solid var(--line); position: relative; }
      .row:hover { background: #1D2737; } .row.sel { background: #212C3E; }
      .row.sel::before { content: ''; position: absolute; left: 0; top: 0; bottom: 0; width: 3px; background: var(--live); }
      .mark { width: 8px; height: 8px; border-radius: 50%; background: var(--c); display: block; }
      .mark.live { box-shadow: 0 0 0 0 var(--live); animation: pulse 2.4s ease-out infinite; }
      .mark.queued, .mark.done { background: none; box-shadow: inset 0 0 0 1.5px var(--c); }
      @keyframes pulse { 0% { box-shadow: 0 0 0 0 rgba(94, 200, 229, .55); } 70%, 100% { box-shadow: 0 0 0 7px rgba(94, 200, 229, 0); } }
      .title { font-size: 14px; font-weight: 500; } .num { color: var(--muted); margin-right: 6px; font-variant-numeric: tabular-nums; }
      .why { font-size: 12.5px; color: var(--muted); margin-top: 2px; } .why b { color: var(--c); font-weight: 500; }
      .meta { display: flex; gap: 12px; color: var(--muted); font-size: 12px; }
      .ctl { display: flex; gap: 6px; }
      .ctl button, .panel button { background: #243044; border: 0; border-radius: 7px; padding: 5px 11px; color: var(--ink); font-size: 12.5px; font-weight: 500; }
      .ctl button:hover, .panel button:hover { background: #2E3C53; }
      .ctl button.danger, .panel button.danger { color: var(--attention); }
      .empty-c { padding: 10px 16px; color: var(--muted); border-top: 1px solid var(--line); font-size: 12.5px; }
      .panel { background: var(--log-bg); border-left: 1px solid var(--line); }
      .ph { padding: 20px 24px 16px; }
      .ph .num { color: var(--muted); } .ph h2 { font-size: 21px; line-height: 1.2; margin: 4px 0 12px; font-weight: 700; }
      .ph .status { display: flex; gap: 10px; align-items: center; }
      dl.facts { display: grid; grid-template-columns: repeat(4, auto); gap: 2px 18px; margin: 16px 0 0; font-size: 12.5px; }
      dl.facts dt { color: var(--muted); } dl.facts dd { margin: 0 0 6px; }
      .close { position: absolute; right: 14px; top: 14px; background: none !important; font-size: 18px; color: var(--muted) !important; }
      .log { background: var(--log-bg); color: var(--log-ink); }
      .logbar { display: flex; gap: 16px; padding: 8px 24px; color: var(--muted); font-size: 12px; border-top: 1px solid var(--line); }
      .logbar label { display: flex; gap: 5px; align-items: center; }
      .line { padding: 1px 24px; font: 12px/1.65 var(--mono); } .line.report { color: var(--waiting); } .line.pass { color: var(--live); }
      form label { display: grid; gap: 5px; margin-bottom: 12px; }
      form input { font: inherit; padding: 8px 10px; border: 1px solid var(--line); border-radius: 8px; background: var(--surface); color: var(--ink); }
      form .go { background: var(--live) !important; color: #0D2630 !important; }
    `,
  },
};
const sheets = {};
export const sheet = (t) => {
  if (!sheets[t]) {
    const s = new CSSStyleSheet(); s.replaceSync(shared + layout + THEMES[t].css); sheets[t] = s;
  }
  return sheets[t];
};
// Structure every theme shares.
const layout = `
  .app { display: grid; grid-template-rows: auto 1fr; height: 100%; }
  .body { display: grid; grid-template-columns: 1fr auto; min-height: 0; }
  .scroll { overflow: auto; min-height: 0; padding-bottom: 80px; }
  .scroll, .lines, .ph { scrollbar-width: thin; scrollbar-color: var(--line) transparent; }
  .panel { width: 0; overflow: hidden; position: relative; display: grid; grid-template-rows: auto 1fr; min-height: 0; }
  .panel.on { width: min(600px, 42vw); }
  .ph { overflow: auto; max-height: 55vh; }
  .log { display: grid; grid-template-rows: auto 1fr; min-height: 0; }
  .lines { overflow: auto; padding: 8px 0 60px; }
  .hide-output .output, .hide-report .report, .hide-pass .pass { display: none; }
  .row { cursor: pointer; }
  .meta, .ctl { white-space: nowrap; }
  .earlier { margin: 14px 0 0; padding: 0; list-style: none; font-size: 13px; } .earlier li { margin: 3px 0; }
  .cond-list { margin: 10px 0; padding-left: 18px; }
`;

// ---------- base element ----------
class R extends HTMLElement {
  connectedCallback() {
    if (!this.shadowRoot) {
      this.attachShadow({ mode: 'open' }).adoptedStyleSheets = [sheet(THEME)];
      this.shadowRoot.addEventListener('click', (e) => {
        const a = e.target.closest('[data-act]');
        if (a) { e.stopPropagation(); dispatch(a.dataset.act, { ...a.dataset }); return; }
        const o = e.target.closest('[data-open]');
        if (o) { e.stopPropagation(); location.hash = o.dataset.open; }
      });
    }
    this._r = () => this.render();
    for (const t of this.on ?? []) t.addEventListener(t === filter ? 'change' : t === window ? 'hashchange' : 'change', this._r);
    this.render();
  }
  disconnectedCallback() { for (const t of this.on ?? []) t.removeEventListener(t === window ? 'hashchange' : 'change', this._r); }
  get on() { return [store]; }
  render() {}
}
const hashIssue = () => (location.hash.match(/issue=([^&]+)/) ?? [])[1];

// ---------- dark palettes for H (variants J, K, L) ----------
// Same tokens as H's light set. Each is paired with H light and a Light / Dark / System control.
const DARK = {
  // J Graphite: neutral grey, the closest to H's light ledger turned over.
  graphite: { '--bg': '#18191B', '--surface': '#1F2023', '--ink': '#ECEDEE', '--muted': '#9A9FA6', '--line': '#2E3034',
    '--live': '#4C8DFF', '--attention': '#FF6B5E', '--queued': '#3DD68C', '--waiting': '#F5B93F', '--done': '#5F646B',
    '--log-bg': '#141517', '--log-ink': '#D5D8DC', '--sel': '#2A2C30', '--cond-quiet': '#F5B93F', '--on-ink': '#18191B',
    '--shadow': 'rgba(0, 0, 0, .55)', '--log-report': '#B79CFF', '--log-pass': '#7DB0FF' },
  // K Ink: blue-black like fountain-pen ink, cooler and a little richer.
  ink: { '--bg': '#0F1626', '--surface': '#141C2E', '--ink': '#E6EAF2', '--muted': '#8D97AB', '--line': '#222C40',
    '--live': '#6EA8FF', '--attention': '#FF7A70', '--queued': '#5BD6A0', '--waiting': '#F2C063', '--done': '#4E5A70',
    '--log-bg': '#0C1220', '--log-ink': '#CBD3E1', '--sel': '#1C2740', '--cond-quiet': '#F2C063', '--on-ink': '#0F1626',
    '--shadow': 'rgba(0, 0, 0, .6)', '--log-report': '#C3A6FF', '--log-pass': '#8EC1FF' },
  // L Dim: warm grey at lower contrast, for long evenings.
  dim: { '--bg': '#22211F', '--surface': '#282725', '--ink': '#D9D6D0', '--muted': '#9A958C', '--line': '#383632',
    '--live': '#7AA2E3', '--attention': '#E9776B', '--queued': '#82C08F', '--waiting': '#D9AE5C', '--done': '#6B675F',
    '--log-bg': '#1D1C1A', '--log-ink': '#CFCBC3', '--sel': '#32302C', '--cond-quiet': '#D9AE5C', '--on-ink': '#22211F',
    '--shadow': 'rgba(0, 0, 0, .45)', '--log-report': '#C1A3E0', '--log-pass': '#8FB3E8' },
};
const MODE_KEY = 'gale-prototype-mode';
const getMode = () => { try { return localStorage.getItem(MODE_KEY) ?? 'system'; } catch { return 'system'; } };
const setMode = (m) => { try { localStorage.setItem(MODE_KEY, m); } catch {} };
const systemDark = matchMedia('(prefers-color-scheme: dark)');

// ---------- the app ----------
for (const [tag, T, dark] of [['r-app-g', 'G'], ['r-app-h', 'H'], ['r-app-i', 'I'],
  ['r-app-j', 'H', 'graphite'], ['r-app-k', 'H', 'ink'], ['r-app-l', 'H', 'dim']]) {
  def(tag, class extends HTMLElement {
    applyMode() {
      const mode = getMode();
      const isDark = dark && (mode === 'dark' || (mode === 'system' && systemDark.matches));
      Object.entries({ ...THEMES[T].vars, ...(isDark ? DARK[dark] : {}) }).forEach(([k, v]) => this.style.setProperty(k, v));
      this.style.colorScheme = isDark ? 'dark' : 'light';
      this.shadowRoot?.querySelectorAll('.mode button').forEach((b) => b.setAttribute('aria-checked', String(b.dataset.mode === mode)));
      const st = this.shadowRoot?.querySelector('.mode-state');
      if (st) st.textContent = mode === 'system' ? `System is ${systemDark.matches ? 'dark' : 'light'}` : '';
    }
    disconnectedCallback() { systemDark.removeEventListener('change', this._m); }
    connectedCallback() {
      THEME = T;
      filter.groups.clear(); filter.statuses.clear(); filter.consumers.clear();
      this._m = () => this.applyMode();
      systemDark.addEventListener('change', this._m); // System tracks the OS live
      this.applyMode();
      this.style.display = 'block'; this.style.height = '100%';
      const root = this.shadowRoot ?? this.attachShadow({ mode: 'open' });
      root.adoptedStyleSheets = [sheet(T)];
      root.innerHTML = `<div class="app">
        <header class="header">
          <div class="wordmark"><svg viewBox="0 0 22 18" width="22" height="18" aria-hidden="true"><path d="M1 1 L21 5 L1 9 Z"/><path d="M1 9 L21 13 L1 17 Z"/></svg>gale</div>
          <r-capacity></r-capacity>
          <input type="search" placeholder="Filter issues" aria-label="Filter issues">
          ${dark ? `<div class="mode" role="radiogroup" aria-label="Appearance" title="">
            ${['light', 'dark', 'system'].map((m) => `<button role="radio" data-mode="${m}">${m[0].toUpperCase() + m.slice(1)}</button>`).join('')}</div>` : ''}
          <button class="add">Add Consumer</button>
        </header>
        <div class="body"><div class="scroll"><r-filter></r-filter><r-list></r-list></div><r-panel></r-panel></div></div>`;
      root.querySelector('input').oninput = (e) => filter.set('text', e.target.value);
      root.querySelector('.add').onclick = () => (location.hash = 'add');
      root.querySelectorAll('.mode button').forEach((b) => b.onclick = () => { setMode(b.dataset.mode); this.applyMode(); });
      this.applyMode();
    }
  });
}

def('r-capacity', class extends R {
  render() { this.shadowRoot.innerHTML = CAP[THEME](capacity()); }
});

def('r-filter', class extends R {
  get on() { return [store, filter]; }
  render() {
    const all = rows().filter((x) => filter.match(x, 'groups'));
    const cur = [...filter.groups][0] ?? '';
    this.shadowRoot.innerHTML = `<nav class="filter">
      <button data-g="" class="${cur ? '' : 'on'}">All<span class="n tnum">${all.length}</span></button>
      ${GROUPS.map(([k, l]) => `<button data-g="${k}" class="g-${k} ${cur === k ? 'on' : ''}">${l}<span class="n tnum">${all.filter((x) => x.group === k).length}</span></button>`).join('')}</nav>`;
    this.shadowRoot.querySelectorAll('[data-g]').forEach((b) => b.onclick = () => filter.set('groups', new Set(b.dataset.g ? [b.dataset.g] : [])));
  }
});

def('r-list', class extends R {
  get on() { return [store, filter, window]; }
  render() {
    const xs = rows().filter((x) => filter.match(x));
    const sel = hashIssue();
    this.shadowRoot.innerHTML = store.state.consumers.map((c) => {
      const mine = xs.filter((x) => x.consumer === c.name);
      const live = store.state.runs.filter((r) => isLive(r) && r.consumer === c.name).length;
      const conds = conditions(c);
      const bad = conds.some((k) => k.tone === 'bad');
      return `<section class="consumer">
        <div class="ch ${bad ? '' : 'quiet'}">
          <a class="name" data-open="consumer=${c.name}">${c.name}</a>
          <span class="facts"><span>${c.repo}</span><span class="tnum">${c.cap === Infinity ? `${live} Runs, no cap` : `${live} of ${c.cap} Runs`}</span><span>${c.footprint} GiB each</span></span>
          <span class="spacer"></span>
          ${conds.length ? `<span class="cond">${condSentence(c)[0]}</span>` : ''}
          ${c.paused || c.unhealthy ? `<button data-act="resume" data-consumer="${c.name}">Resume</button>` : `<button data-act="pause" data-consumer="${c.name}">Pause</button>`}
        </div>
        ${mine.map((x) => `<div class="row g-${x.group} ${sel === x.key ? 'sel' : ''}" data-open="issue=${x.key}">
          ${MARK[THEME](x.group, x)}
          <div><div class="title"><span class="num">#${x.n}</span>${x.title}</div>
            <div class="why"><b>${STATUS[x.status] ?? x.status}</b>${statusLine(x).slice((STATUS[x.status] ?? x.status).length)}</div></div>
          <div class="meta"><span>${x.kind}</span><span class="tnum">${x.t ? fmtAgo(x.t) : ''}</span></div>
          <div class="ctl">${buttonsFor(x)}</div></div>`).join('') || `<div class="empty-c">Nothing here matches this filter.</div>`}
      </section>`;
    }).join('');
  }
});

// ---------- the panel ----------
def('r-panel', class extends R {
  get on() { return [window]; }
  connectedCallback() {
    super.connectedCallback();
    this._c = () => { // follow the issue into a new Run
      const m = location.hash.match(/issue=([^/]+)\/(\d+)/);
      if (!m || location.hash.includes('run=')) return;
      const latest = store.state.runs.find((r) => r.consumer === m[1] && r.n === Number(m[2]));
      if ((latest?.id ?? null) !== this.logId) this.render();
    };
    store.addEventListener('change', this._c);
  }
  disconnectedCallback() { super.disconnectedCallback(); store.removeEventListener('change', this._c); }
  render() {
    const h = location.hash;
    const m = h.match(/issue=([^/]+)\/(\d+)/);
    const runId = (h.match(/run=(\d+)/) ?? [])[1];
    const cons = (h.match(/consumer=([^&]+)/) ?? [])[1];
    let body = '';
    this.logId = null;
    if (m) {
      const r = runId ? run(runId) : store.state.runs.find((x) => x.consumer === m[1] && x.n === Number(m[2]));
      this.logId = r?.id ?? null;
      body = `<r-issue consumer="${m[1]}" n="${m[2]}" run-id="${r?.id ?? ''}"></r-issue>${r ? `<r-log run-id="${r.id}"></r-log>` : '<div></div>'}`;
    } else if (cons) body = `<r-consumer consumer="${cons}"></r-consumer><div></div>`;
    else if (h.includes('add')) body = `<r-add></r-add><div></div>`;
    this.shadowRoot.innerHTML = `<aside class="panel ${body ? 'on' : ''}">${body ? `<button class="close" aria-label="Close" onclick="location.hash=''">✕</button>` : ''}${body}</aside>`;
    this.style.display = 'contents';
  }
});

def('r-issue', class extends R {
  render() {
    const cn = this.getAttribute('consumer'); const n = Number(this.getAttribute('n'));
    const x = rows().find((y) => y.key === `${cn}/${n}`);
    if (!x) { this.shadowRoot.innerHTML = `<div class="ph">This issue has left every Queue.</div>`; return; }
    const r = run(this.getAttribute('run-id'));
    const others = x.runs.filter((y) => y !== r);
    this.shadowRoot.innerHTML = `<div class="ph g-${x.group}">
      <div class="num"><a data-open="consumer=${cn}">${cn}</a> #${n}</div>
      <h2>${x.title}</h2>
      <div class="status">${MARK[THEME](x.group, x)}<span>${statusLine(x)}</span></div>
      <div class="ctl" style="margin-top:12px">${buttonsFor(x)}</div>
      ${r ? `<dl class="facts"><dt>Run</dt><dd class="tnum">${r.id}</dd><dt>Kind</dt><dd>${r.kind}</dd>
        <dt>Revision</dt><dd>${r.rev}</dd><dt>Footprint</dt><dd>${r.footprint} GiB</dd>
        <dt>Started</dt><dd>${fmtAgo(r.started)} ago</dd>${r.ended ? `<dt>Ended</dt><dd>${fmtAgo(r.ended)} ago</dd>` : ''}
        ${r.reason ? `<dt>Reason</dt><dd>${r.reason}</dd>` : ''}</dl>` : '<p>No Runs yet.</p>'}
      ${others.length ? `<ul class="earlier">${others.map((o) => `<li><a data-open="issue=${cn}/${n}&run=${o.id}">Run ${o.id}</a>, ${o.state === 'settled' ? o.outcome : o.state}, ${fmtAgo(o.started)} ago</li>`).join('')}</ul>` : ''}
    </div>`;
  }
});

def('r-consumer', class extends R {
  render() {
    const c = consumer(this.getAttribute('consumer'));
    const live = store.state.runs.filter((r) => isLive(r) && r.consumer === c.name).length;
    this.shadowRoot.innerHTML = `<div class="ph"><div class="num">${c.repo}</div><h2>${c.name}</h2>
      ${conditions(c).length ? `<ul class="cond-list">${condSentence(c).map((s) => `<li>${s}</li>`).join('')}</ul>` : '<p>Healthy.</p>'}
      <div class="ctl">${c.paused || c.unhealthy ? `<button data-act="resume" data-consumer="${c.name}">Resume</button>` : `<button data-act="pause" data-consumer="${c.name}">Pause</button>`}</div>
      <dl class="facts"><dt>Prepared</dt><dd>${c.prepared?.rev ?? 'none'}</dd><dt>Tip</dt><dd>${c.tip}</dd>
        <dt>Flake path</dt><dd>${c.flakePath}</dd><dt>Runs</dt><dd class="tnum">${live} of ${c.cap}</dd><dt>Footprint</dt><dd>${c.footprint} GiB</dd></dl></div>`;
  }
});

def('r-add', class extends R {
  get on() { return []; }
  render() {
    this.shadowRoot.innerHTML = `<div class="ph"><h2>Add a Consumer</h2><form>
      <label>GitHub repo<input name="repo" placeholder="owner/name" required pattern="[^/]+/[^/]+"></label>
      <label>Path to the Consumer flake<input name="flakePath" value="."></label>
      <label>Most Runs at once<input name="cap" type="number" min="1" value="1"></label>
      <p>gale clones the repo and Prepares its default branch. You can add Secrets once it’s added.</p>
      <button class="go">Add Consumer</button></form></div>`;
    this.shadowRoot.querySelector('form').onsubmit = (e) => {
      e.preventDefault();
      const d = Object.fromEntries(new FormData(e.target));
      dispatch('addConsumer', d);
      location.hash = 'consumer=' + d.repo.split('/').pop();
    };
  }
});

def('r-log', class extends HTMLElement {
  connectedCallback() {
    this.id_ = Number(this.getAttribute('run-id'));
    const root = this.shadowRoot ?? this.attachShadow({ mode: 'open' });
    root.adoptedStyleSheets = [sheet(THEME)];
    this.style.display = 'grid'; this.style.minHeight = '0';
    root.innerHTML = `<div class="log" style="height:100%"><div class="logbar"><span>Log for Run ${this.id_}</span>
      ${[['output', 'Output'], ['report', 'Report'], ['pass', 'Agent']].map(([s, l]) => `<label><input type="checkbox" checked data-src="${s}">${l}</label>`).join('')}</div>
      <div class="lines"></div></div>`;
    this.box = root.querySelector('.lines');
    root.querySelectorAll('[data-src]').forEach((cb) => cb.onchange = () => this.box.classList.toggle('hide-' + cb.dataset.src, !cb.checked));
    for (const l of store.state.logs.get(this.id_) ?? []) this.add(l);
    this._l = (e) => e.detail.id === this.id_ && this.add(e.detail.line);
    store.addEventListener('log', this._l);
    openLog(this.id_);
  }
  disconnectedCallback() { store.removeEventListener('log', this._l); closeLog(this.id_); }
  add(l) {
    const stick = this.box.scrollTop + this.box.clientHeight >= this.box.scrollHeight - 4;
    const d = document.createElement('div'); d.className = 'line ' + l.src; d.textContent = l.text;
    this.box.append(d);
    if (stick) this.box.scrollTop = this.box.scrollHeight;
  }
});
