/**
 * Settings → Forges without the DOM (R-WEB-5): which Forges need attention,
 * which one opens, and what each ledger row reads.
 */

/** Whether a Forge has stopped work: with no Consumers, nothing is waiting on it. */
export const isProblem = (f) => f.consumers > 0 && (f.health === 'credential_failing' || f.health === 'down');

/** The line above the ledger; empty when nothing needs attention. */
export function attentionText(forges) {
  const n = forges.filter(isProblem).length;
  if (!n) return '';
  return `${n} Forge${n === 1 ? ' needs' : 's need'} attention.`;
}

/** The Forge the detail opens on, before the Operator picks one. */
export function opensOn(forges, named) {
  if (forges.some((f) => f.name === named)) return named;
  return forges.find(isProblem)?.name ?? 'github';
}

const HEALTH = {
  polling: { mark: 'ok', word: 'Polling' },
  credential_failing: { mark: 'attention', word: 'Credential failing' },
  down: { mark: 'blocked', word: 'Down' },
  no_consumers: { mark: 'done', word: 'No Consumers' },
};

const SLOW_SECONDS = 300;

function duration(s) {
  if (s < 120) return `${s} s`;
  const rest = s % 60;
  return `${Math.floor(s / 60)} min${rest ? ` ${rest} s` : ''}`;
}

/** A `forge` snapshot as the ledger and the detail's facts read it. */
export function ledgerRow(f) {
  const idle = f.consumers === 0;
  return {
    name: f.name,
    base: f.base_url,
    ...(HEALTH[f.health] ?? { mark: 'done', word: 'Unknown' }),
    interval: idle ? '—' : duration(f.interval_seconds),
    warn: !idle && f.interval_seconds > SLOW_SECONDS,
    stretched: !idle && f.stretched,
    consumers: f.consumers,
    idle,
  };
}

/** The banner over a Forge that needs attention; empty otherwise. */
export function bannerText(f) {
  if (!isProblem(f)) return '';
  const bad = ['failed', 'missing'].includes(f.credential?.status);
  const raw = bad ? (f.credential.reason ?? 'The credential is not set.') : (f.poll?.reason ?? '');
  const reason = raw && !/[.!?]$/.test(raw) ? `${raw}.` : raw;
  const whose = `its ${f.consumers} Consumer${f.consumers === 1 ? '' : 's'}`;
  return [`${HEALTH[f.health].word}.`, reason, `Polling and launches have stopped for ${whose}.`].filter(Boolean).join(' ');
}
