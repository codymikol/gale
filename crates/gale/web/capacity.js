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

/**
 * The `#capacity` panel's split of one Host's Capacity (R-WEB-4): each live
 * Run's Footprint, the Prepare reservation, held Capacity naming its
 * candidate, then what is free (or over-committed), as `{label, bytes}`.
 */
export function splitRows(host) {
  const rows = (host?.runs ?? []).map((r) => ({
    label: `${r.consumer}#${r.issue} (Run ${r.run})`,
    bytes: r.footprint_bytes,
  }));
  if (host?.prepare) {
    rows.push({ label: `Prepare reservation (${host.prepare.consumer})`, bytes: host.prepare.reservation_bytes });
  }
  if (host?.held) {
    rows.push({ label: `Held for ${host.held.consumer}#${host.held.issue}`, bytes: host.held.bytes });
  }
  if (host?.capacity_bytes != null) {
    const left = host.capacity_bytes - (host.used_bytes ?? 0);
    rows.push(left >= 0 ? { label: 'Free', bytes: left } : { label: 'Over-committed', bytes: -left });
  }
  return rows;
}

/** A candidate's facts for the walk-order list: "dispatch · high · 7 GiB". */
export function candidateFacts(c) {
  return `${c.kind} · ${c.tier} · ${gib(c.footprint_bytes)} GiB${c.run_next ? ' · Run next' : ''}`;
}

/** Pauses (`true`) or Resumes all of gale (G-2). Resolves to `status`. */
export async function setGalePaused(paused) {
  const res = await fetch(paused ? '/api/pause' : '/api/resume', { method: 'POST' });
  const json = await res.json();
  if (!res.ok) throw new Error(json?.error?.message ?? `gale answered ${res.status}.`);
  return json;
}
