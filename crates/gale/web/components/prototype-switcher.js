// PROTOTYPE — throwaway, branch prototype/forges-web only. Never merge.
// The floating variant bar: ← label →, plus the scenario toggle. Arrow keys
// cycle too, except while typing.
import { VARIANTS, variant, scenario } from './prototype-forges.js';

function go(next) {
  const p = new URLSearchParams(location.search);
  for (const [k, v] of Object.entries(next)) p.set(k, v);
  location.search = p.toString(); // reloads, keeping the hash
}

const idx = VARIANTS.findIndex(([k]) => k === variant);
const step = (d) => go({ variant: VARIANTS[(idx + d + VARIANTS.length) % VARIANTS.length][0] });

const bar = document.createElement('div');
bar.setAttribute('style', [
  'position:fixed', 'left:50%', 'bottom:18px', 'transform:translateX(-50%)', 'z-index:9999',
  'display:flex', 'gap:10px', 'align-items:center', 'padding:8px 14px', 'border-radius:999px',
  'background:#111', 'color:#fff', 'font:13px/1 system-ui,sans-serif', 'box-shadow:0 6px 24px rgba(0,0,0,.35)',
].join(';'));
const btn = 'background:#333;color:#fff;border:0;border-radius:99px;padding:5px 10px;cursor:pointer;font:inherit';
bar.innerHTML = `
  <button style="${btn}" data-d="-1" aria-label="Previous variant">←</button>
  <span><b>${variant}</b> (${VARIANTS[idx][1]})</span>
  <button style="${btn}" data-d="1" aria-label="Next variant">→</button>
  <span style="opacity:.4">|</span>
  <button style="${btn}" data-s>${scenario === 'unused' ? 'Scenario: GitHub unused' : 'Scenario: normal'}</button>`;
for (const b of bar.querySelectorAll('[data-d]')) b.addEventListener('click', () => step(Number(b.dataset.d)));
bar.querySelector('[data-s]').addEventListener('click', () => go({ scenario: scenario === 'unused' ? 'normal' : 'unused' }));
document.body.append(bar);

window.addEventListener('keydown', (e) => {
  const t = e.composedPath()[0];
  if (t instanceof HTMLElement && (t.matches('input, textarea') || t.isContentEditable)) return;
  if (e.key === 'ArrowLeft') step(-1);
  if (e.key === 'ArrowRight') step(1);
});
