/**
 * Capacity in words (R-WEB-1, R-ADM-2), from a Host in the `status`
 * snapshot: `{ capacity_bytes, used_bytes, runs, conditions, … }`.
 */

export const GIB = 1024 ** 3;

/** Bytes as GiB for a sentence: 31, 12.5, 0.3. */
export function gib(bytes) {
  return String(Math.round((bytes / GIB) * 10) / 10);
}

/** "4 Runs are using 20 of 31 GiB.", or the Host's condition when gale has no Capacity. */
export function capacitySentence(host) {
  if (host?.capacity_bytes == null) {
    return host?.conditions?.[0]?.sentence ?? 'gale has not measured Capacity yet.';
  }
  const n = host.runs?.length ?? 0;
  const cap = gib(host.capacity_bytes);
  let s =
    n === 0
      ? `No Runs are using any of ${cap} GiB.`
      : `${n} ${n === 1 ? 'Run is' : 'Runs are'} using ${gib(host.used_bytes)} of ${cap} GiB.`;
  if (host.used_bytes > host.capacity_bytes) {
    s += ' That is more than Capacity, so nothing new launches until Runs end.';
  }
  return s;
}

/** The share of Capacity in use, from 0 to 1. */
export function usedFraction(host) {
  if (!host?.capacity_bytes) return 0;
  return Math.min(1, Math.max(0, host.used_bytes / host.capacity_bytes));
}
