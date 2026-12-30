/**
 * The right-hand panel's routes, addressed in the URL hash (R-WEB-4):
 * `#issue=<consumer>/<n>[&run=<id>]`, `#consumer=<name>`, `#capacity`,
 * `#settings=<tab>[&forge=<name>]` and `#add`.
 */

/** The Settings tabs (R-WEB-5), in order: [id, label]. */
export const SETTINGS_TABS = [
  ['forges', 'Forges'],
  ['secrets', 'Secrets'],
  ['capacity', 'Capacity'],
  ['history', 'History'],
  ['browser', 'This browser'],
];

/**
 * Parses a location hash into `{ name, ...params }`, or `null` when no
 * panel is open. Unknown routes are `null` too.
 */
export function parseRoute(hash) {
  const text = String(hash ?? '').replace(/^#/, '');
  if (!text) return null;
  const params = new URLSearchParams(text);
  const [first] = params.keys();
  const value = params.get(first) ?? '';
  switch (first) {
    case 'settings': {
      const tab = SETTINGS_TABS.some(([id]) => id === value) ? value : SETTINGS_TABS[0][0];
      const route = { name: 'settings', tab };
      if (tab === 'forges' && params.get('forge')) route.forge = params.get('forge');
      return route;
    }
    case 'issue': {
      const m = value.match(/^(.+)\/(\d+)$/);
      if (!m) return null;
      const route = { name: 'issue', consumer: m[1], issue: Number(m[2]) };
      if (params.get('run')) route.run = params.get('run');
      return route;
    }
    case 'consumer':
      return value ? { name: 'consumer', consumer: value } : null;
    case 'capacity':
    case 'add':
      return { name: first };
    default:
      return null;
  }
}
