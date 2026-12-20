// PROTOTYPE: throwaway. Mounts the variant named by ?variant= and the floating switcher.
import './components.js';
import './variant-a.js';
import './variant-b.js';
import './variant-c.js';
import './lists.js';
import './refined.js';
import './settings.js';

const VARIANTS = [
  ['A', 'Sidebar + pages', 'va-app'],
  ['B', 'One-screen cockpit', 'vb-app'],
  ['C', 'Consumer swimlanes', 'vc-app'],
  ['D', 'C: flat list + chips', 'vd-app'],
  ['E', 'C: sections + filter rail', 've-app'],
  ['F', 'C: grouped by Consumer', 'vf-app'],
  ['G', 'F styled: signal flags', 'r-app-g'],
  ['H', 'F styled: ledger', 'r-app-h'],
  ['I', 'F styled: night watch', 'r-app-i'],
  ['J', 'H + dark: graphite', 'r-app-j'],
  ['K', 'H + dark: ink', 'r-app-k'],
  ['L', 'H + dark: dim', 'r-app-l'],
  ['M', 'Settings: one panel, tabbed forms', 's-app-m'],
  ['N', 'Settings: where they apply, autosave', 's-app-n'],
  ['O', 'Settings: a ledger of sentences', 's-app-o'],
];
const app = document.getElementById('app');

function mount() {
  const key = new URL(location.href).searchParams.get('variant') ?? 'A';
  const v = VARIANTS.find((x) => x[0] === key) ?? VARIANTS[0];
  app.replaceChildren(document.createElement(v[2]));
  bar.querySelector('span').textContent = `${v[0]} (${v[1]})`;
}
function go(delta) {
  const url = new URL(location.href);
  const i = VARIANTS.findIndex((x) => x[0] === (url.searchParams.get('variant') ?? 'A'));
  url.searchParams.set('variant', VARIANTS[(i + delta + VARIANTS.length) % VARIANTS.length][0]);
  url.hash = '';
  history.replaceState(null, '', url);
  mount();
}

// Floating switcher: deliberately not part of the design being judged.
const bar = document.createElement('div');
bar.innerHTML = `<button>←</button><span></span><button>→</button>`;
Object.assign(bar.style, {
  position: 'fixed', bottom: '14px', left: '50%', transform: 'translateX(-50%)', zIndex: 9999,
  display: 'flex', gap: '10px', alignItems: 'center', padding: '6px 10px', borderRadius: '999px',
  background: '#ff2d7a', color: '#fff', font: '600 12px system-ui', boxShadow: '0 4px 16px rgba(0,0,0,.35)',
});
bar.querySelectorAll('button').forEach((b, i) => {
  Object.assign(b.style, { all: 'unset', cursor: 'pointer', padding: '0 6px', fontSize: '14px' });
  b.onclick = () => go(i ? 1 : -1);
});
document.body.append(bar);
addEventListener('keydown', (e) => {
  if (e.composedPath().some((n) => n.matches?.('input, textarea, select, [contenteditable]'))) return;
  if (e.key === 'ArrowLeft') go(-1);
  if (e.key === 'ArrowRight') go(1);
});
mount();
