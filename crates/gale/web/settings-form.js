/**
 * The gale-wide settings (G-3) as the Settings forms show them (R-WEB-5):
 * each field in the unit the Operator types, converted to and from the
 * `/api/settings` document.
 */

import { GIB } from './capacity.js';

/**
 * Each form field: its key in the settings document, the scale from the
 * typed unit, its words, and whether it may be left empty (null).
 */
export const FIELDS = {
  capacity: {
    key: 'capacity_bytes', scale: GIB, unit: 'GiB', optional: true, step: '0.5', min: '0.5',
    label: 'Capacity of Host local', name: 'The Capacity figure',
  },
  overhead: {
    key: 'overhead_bytes', scale: GIB, unit: 'GiB', step: '0.25', min: '0',
    label: 'Added to every Run’s Footprint', name: 'The per-Run overhead',
    hint: 'For the launcher and its Connector sandbox. Default 1.',
  },
  prepare: {
    key: 'prepare_reservation_bytes', scale: GIB, unit: 'GiB', step: '0.5', min: '0',
    label: 'Held while a Prepare runs', name: 'The Prepare reservation',
    hint: 'Only one Prepare runs at a time. Default 2.',
  },
  hold: {
    key: 'hold_wait_seconds', scale: 60, unit: 'minutes', step: '1', min: '0',
    label: 'Hold Capacity for the front candidate after', name: 'The hold wait',
    hint: 'gale stops launching past a candidate that has waited this long. Default 10.',
  },
  retention: {
    key: 'retention_days', scale: 1, unit: 'days', step: '1', min: '1', least: 1,
    label: 'Delete an ended Run’s logs after', name: 'The retention age',
    hint: 'Each Consumer’s newest 20 are always kept. Run history and Actions are kept forever.',
  },
};

const show = (n) => String(Math.round(n * 100) / 100);

/** The typed values of `names` for `settings`. */
export function toInputs(settings, names) {
  const out = {};
  for (const name of names) {
    const f = FIELDS[name];
    const v = settings[f.key];
    out[name] = v == null ? '' : show(v / f.scale);
  }
  return out;
}

/**
 * `settings` with the typed `values` applied: `{ settings }`, or `{ error }`
 * with a sentence naming the field.
 */
export function fromInputs(settings, values) {
  const next = { ...settings };
  for (const [name, raw] of Object.entries(values)) {
    const f = FIELDS[name];
    if (!f) continue;
    const text = String(raw).trim();
    if (text === '') {
      if (f.optional) {
        next[f.key] = null;
        continue;
      }
      return { error: `${f.name} needs a number.` };
    }
    const n = Number(text);
    if (!Number.isFinite(n) || n < 0) return { error: `${f.name} must be a number of ${f.unit}, 0 or more.` };
    if (f.least && n < f.least) return { error: `${f.name} must be at least ${f.least} ${f.unit.replace(/s$/, '')}.` };
    if (f.optional && n === 0) return { error: `${f.name} must be more than 0, or empty to use the measured one.` };
    next[f.key] = Math.round(n * f.scale);
  }
  return { settings: next };
}

/** Whether the typed `values` differ from `settings`. */
export function isChanged(settings, values) {
  const { settings: next, error } = fromInputs(settings, values);
  if (error) return true;
  return Object.keys(values).some((name) => FIELDS[name] && next[FIELDS[name].key] !== settings[FIELDS[name].key]);
}
