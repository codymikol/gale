/**
 * Escapes `value` for HTML text and quoted attributes: `& < > " '`.
 * `null` and `undefined` become the empty string. Every component builds
 * its markup with this one escaper.
 */
export const esc = (value) =>
  String(value ?? '').replace(/[&<>"']/g, (c) => `&#${c.charCodeAt(0)};`);
