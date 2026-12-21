/**
 * Notices in the browser (R-NOT-2, R-NOT-3): the tab title and favicon
 * show the Needs attention count, and, opted in, each new Notice becomes a
 * browser notification while a tab is open. No service worker.
 *
 * The browser remembers the newest Notice id it has seen, so a reload or a
 * reconnect replays nothing; the first snapshot a browser ever sees only
 * sets that mark. Endings are silent and close themselves; problems stay
 * until dismissed. Clicking one focuses the tab and opens its panel (a
 * Notice's `subject` is a panel route).
 */
import { counts } from './queue.js';

/** Where the Problems / Run endings toggles live (R-WEB-5, this browser only). */
export const PREFS_KEY = 'gale.notify';
/** The newest Notice id this browser has seen. */
export const LAST_KEY = 'gale.notify.last';
/** How long an ending's notification stays up. */
export const ENDING_CLOSE_MS = 8000;

const DEFAULT_PREFS = { problems: true, endings: true };

export function loadPrefs(storage = globalThis.localStorage) {
  try {
    const p = JSON.parse(storage.getItem(PREFS_KEY) ?? 'null');
    if (p && typeof p === 'object') {
      return { problems: p.problems !== false, endings: p.endings !== false };
    }
  } catch { /* unreadable: the defaults */ }
  return { ...DEFAULT_PREFS };
}

export function savePrefs(prefs, storage = globalThis.localStorage) {
  try {
    storage.setItem(PREFS_KEY, JSON.stringify({ problems: !!prefs.problems, endings: !!prefs.endings }));
  } catch { /* private mode: not remembered */ }
  globalThis.dispatchEvent?.(new Event('gale-notify'));
}

/** Whether This browser's form differs from what is saved. */
export const browserChanged = (saved, typed) =>
  ['theme', 'problems', 'endings'].some((k) => saved[k] !== typed[k]);

/** The notification permission, in words. */
export function permissionText(permission) {
  switch (permission) {
    case 'granted': return 'Notifications are on for this browser.';
    case 'denied': return 'This browser blocked notifications from gale; allow them in its site settings.';
    case 'default': return 'Allow notifications to hear from gale without watching the tab.';
    default: return 'This browser cannot show notifications.';
  }
}

/** The tab title for `count` issues needing attention. */
export const titleText = (count) => (count > 0 ? `(${count}) gale` : 'gale');

/** The Needs attention count across every Consumer, ignoring the text filter. */
export const attentionCount = (consumers, queues) => counts(consumers, queues, '').attention;

/** The favicon: gale's mark, with the count on a badge when there is one. */
export function faviconHref(count) {
  const label = count > 99 ? '99+' : String(count);
  const badge = count > 0
    ? `<circle cx="22" cy="10" r="10" fill="#d4462a"/><text x="22" y="14" font-size="${label.length > 2 ? 8 : 12}" text-anchor="middle" font-family="sans-serif" font-weight="700" fill="#fff">${label}</text>`
    : '';
  const svg = `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 32 32"><rect x="2" y="6" width="24" height="24" rx="6" fill="#1d1d1b"/><path d="M8 14h12M8 19h9M8 24h12" stroke="#fff" stroke-width="2.4" stroke-linecap="round"/>${badge}</svg>`;
  return `data:image/svg+xml,${encodeURIComponent(svg)}`;
}

/** Turns `notices` snapshots into browser notifications. */
export class Notifier {
  #storage;
  #Notification;
  #win;
  #setTimeout;

  constructor({
    storage = globalThis.localStorage,
    Notification = globalThis.Notification,
    win = globalThis.window,
    setTimeout = globalThis.setTimeout,
  } = {}) {
    this.#storage = storage;
    this.#Notification = Notification;
    this.#win = win;
    this.#setTimeout = setTimeout;
  }

  #last() {
    try {
      const v = this.#storage.getItem(LAST_KEY);
      return v == null ? null : Number(v);
    } catch {
      return null;
    }
  }

  #remember(id) {
    try { this.#storage.setItem(LAST_KEY, String(id)); } catch { /* not remembered */ }
  }

  /** Handles one `notices` snapshot (newest first). */
  onSnapshot(snapshot) {
    const notices = snapshot?.notices ?? [];
    const newest = notices.reduce((m, n) => Math.max(m, n.id), 0);
    const last = this.#last();
    if (last == null || newest > last) this.#remember(Math.max(newest, last ?? 0));
    if (last == null) return;
    const fresh = notices.filter((n) => n.id > last).sort((a, b) => a.id - b.id);
    if (!fresh.length || this.#Notification?.permission !== 'granted') return;
    const prefs = loadPrefs(this.#storage);
    for (const n of fresh) {
      if (n.level === 'ending' ? prefs.endings : prefs.problems) this.#show(n);
    }
  }

  #show(notice) {
    const ending = notice.level === 'ending';
    const options = { body: notice.text, tag: String(notice.id), data: { subject: notice.subject } };
    if (ending) options.silent = true;
    else options.requireInteraction = true;
    let shown;
    try {
      shown = new this.#Notification('gale', options);
    } catch {
      return; // e.g. the browser wants a service worker for these
    }
    shown.onclick = () => {
      this.#win?.focus?.();
      if (this.#win?.location) this.#win.location.hash = notice.subject;
      shown.close();
    };
    if (ending) this.#setTimeout(() => shown.close(), ENDING_CLOSE_MS);
  }
}
