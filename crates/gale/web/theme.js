// The Light / Dark / System choice (R-WEB-5 "This browser"). Only the
// browser stores it. System is the default and is applied purely in CSS, so
// it follows prefers-color-scheme live.

const KEY = 'gale.theme';
const MODES = ['light', 'dark', 'system'];

export function getTheme() {
  try {
    const mode = localStorage.getItem(KEY);
    return MODES.includes(mode) ? mode : 'system';
  } catch {
    return 'system';
  }
}

export function setTheme(mode) {
  if (!MODES.includes(mode)) throw new Error(`unknown theme ${mode}`);
  try { localStorage.setItem(KEY, mode); } catch { /* private mode: not remembered */ }
  window.dispatchEvent(new CustomEvent('gale-theme', { detail: mode }));
}

/** Reflects the stored choice onto the app root's data-theme attribute. */
export function applyTheme(root, mode = getTheme()) {
  if (mode === 'system') root.removeAttribute('data-theme');
  else root.setAttribute('data-theme', mode);
}
