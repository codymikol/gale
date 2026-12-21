// Capacity in the header (R-WEB-1, R-WEB-9) and the Capacity and History
// settings forms (R-WEB-5), under Node's test runner.
import { test } from 'node:test';
import assert from 'node:assert/strict';

class FakeEventSource extends EventTarget {
  static all = [];
  constructor(url) {
    super();
    this.url = url;
    FakeEventSource.all.push(this);
  }
  emit(type, data, id = '') {
    this.dispatchEvent(Object.assign(new Event(type), { data: JSON.stringify(data), lastEventId: id }));
  }
  close() {}
}

globalThis.EventSource = FakeEventSource;
globalThis.CSSStyleSheet ??= class { replaceSync() {} };
globalThis.HTMLElement ??= class extends EventTarget {
  attachShadow() {
    this.shadowRoot = { adoptedStyleSheets: [], innerHTML: '' };
    return this.shadowRoot;
  }
};
globalThis.customElements ??= { define() {} };

const GIB = 1024 ** 3;
const { capacitySentence, usedFraction } = await import('../web/capacity.js');
const { FIELDS, toInputs, fromInputs, isChanged } = await import('../web/settings-form.js');
const { GaleCapacity } = await import('../web/components/gale-capacity.js');

const host = (over = {}) => ({
  name: 'local',
  runtime: 'podman',
  measured_bytes: 31 * GIB,
  capacity_bytes: 31 * GIB,
  capacity_source: 'measured',
  used_bytes: 0,
  runs: [],
  conditions: [],
  ...over,
});

test('the header sentence counts Runs against Capacity', () => {
  assert.equal(capacitySentence(host()), 'No Runs are using any of 31 GiB.');
  assert.equal(
    capacitySentence(host({ used_bytes: 6 * GIB, runs: [{ run: 'A', footprint_bytes: 6 * GIB }] })),
    '1 Run is using 6 of 31 GiB.',
  );
  const runs = [1, 2, 3, 4].map((i) => ({ run: `R${i}`, footprint_bytes: 5 * GIB }));
  assert.equal(capacitySentence(host({ used_bytes: 20 * GIB, runs })), '4 Runs are using 20 of 31 GiB.');
  assert.equal(capacitySentence(host({ capacity_bytes: 12.5 * GIB })), 'No Runs are using any of 12.5 GiB.');
});

test('an over-commit says nothing new launches', () => {
  const runs = [{ run: 'A', footprint_bytes: 20 * GIB }];
  const s = capacitySentence(host({ capacity_bytes: 12 * GIB, used_bytes: 20 * GIB, runs }));
  assert.match(s, /^1 Run is using 20 of 12 GiB\. /);
  assert.match(s, /nothing new launches/);
  assert.equal(usedFraction(host({ capacity_bytes: 12 * GIB, used_bytes: 20 * GIB })), 1);
});

test('the bar fills with the share of Capacity in use', () => {
  assert.equal(usedFraction(host()), 0);
  assert.equal(usedFraction(host({ capacity_bytes: 20 * GIB, used_bytes: 5 * GIB })), 0.25);
  assert.equal(usedFraction(host({ capacity_bytes: null })), 0);
});

test('a Host with no container runtime reads as its condition, not a blank', () => {
  const sentence = 'gale found no container runtime on this Host.';
  const h = host({
    runtime: null,
    measured_bytes: null,
    capacity_bytes: null,
    conditions: [{ code: 'no_container_runtime', sentence }],
  });
  assert.equal(capacitySentence(h), sentence);
});

test('gale-capacity follows the status snapshot live', async () => {
  const { store } = await import('../web/store.js');
  const el = new GaleCapacity();
  el.connectedCallback();
  const es = FakeEventSource.all.at(-1);

  es.emit('status', { version: '0', schema: 2, hosts: [host()] }, '1');
  assert.match(el.shadowRoot.innerHTML, /No Runs are using any of 31 GiB\./);

  es.emit('status', { version: '0', schema: 2, hosts: [host({ capacity_bytes: 12 * GIB, capacity_source: 'operator' })] }, '2');
  assert.match(el.shadowRoot.innerHTML, /any of 12 GiB\./);
  assert.match(el.shadowRoot.innerHTML, /class="hair"/);

  el.disconnectedCallback();
  assert.ok(store);
});

const defaults = {
  capacity_bytes: null,
  overhead_bytes: GIB,
  prepare_reservation_bytes: 2 * GIB,
  hold_wait_seconds: 600,
  retention_days: 30,
};

test('settings show in the units the Operator types', () => {
  assert.deepEqual(toInputs(defaults, ['capacity', 'overhead', 'prepare', 'hold', 'retention']), {
    capacity: '',
    overhead: '1',
    prepare: '2',
    hold: '10',
    retention: '30',
  });
  assert.equal(toInputs({ ...defaults, capacity_bytes: 24.5 * GIB }, ['capacity']).capacity, '24.5');
});

test('typed values become a whole settings document', () => {
  const { settings, error } = fromInputs(defaults, {
    capacity: '24',
    overhead: '1.5',
    prepare: '2',
    hold: '5',
  });
  assert.equal(error, undefined);
  assert.deepEqual(settings, {
    capacity_bytes: 24 * GIB,
    overhead_bytes: 1.5 * GIB,
    prepare_reservation_bytes: 2 * GIB,
    hold_wait_seconds: 300,
    retention_days: 30,
  });
});

test('an empty Capacity figure means measured', () => {
  const { settings } = fromInputs({ ...defaults, capacity_bytes: 24 * GIB }, { capacity: '  ' });
  assert.equal(settings.capacity_bytes, null);
});

test('a missing or negative number is an error in words', () => {
  assert.match(fromInputs(defaults, { overhead: '' }).error, /overhead/i);
  assert.match(fromInputs(defaults, { hold: '-1' }).error, /hold/i);
  assert.match(fromInputs(defaults, { retention: '0' }).error, /at least 1/);
  assert.match(fromInputs(defaults, { capacity: 'lots' }).error, /Capacity/);
});

test('Save changes is only worth pressing when something changed', () => {
  assert.equal(isChanged(defaults, { capacity: '', overhead: '1' }), false);
  assert.equal(isChanged(defaults, { capacity: '8' }), true);
  assert.equal(isChanged(defaults, { retention: '30' }), false);
  assert.equal(isChanged(defaults, { retention: 'x' }), true);
  assert.ok(FIELDS.capacity.label);
});

const { splitRows, candidateFacts } = await import('../web/capacity.js');

test('the #capacity split names each live Run, the Prepare, the hold and what is free', () => {
  const h = host({
    capacity_bytes: 31 * GIB,
    used_bytes: 24 * GIB,
    runs: [{ run: '01J', consumer: 'api', issue: 12, footprint_bytes: 7 * GIB }],
    prepare: { consumer: 'web', sha: 'abc', reservation_bytes: 2 * GIB },
    held: { consumer: 'big', issue: 5, bytes: 15 * GIB },
  });
  assert.deepEqual(splitRows(h), [
    { label: 'api#12 (Run 01J)', bytes: 7 * GIB },
    { label: 'Prepare reservation (web)', bytes: 2 * GIB },
    { label: 'Held for big#5', bytes: 15 * GIB },
    { label: 'Free', bytes: 7 * GIB },
  ]);
  assert.deepEqual(splitRows(host({ capacity_bytes: 10 * GIB, used_bytes: 14 * GIB })), [
    { label: 'Over-committed', bytes: 4 * GIB },
  ]);
});

test('a candidate shows its Kind, tier and Footprint', () => {
  assert.equal(
    candidateFacts({ kind: 'research', tier: 'low', footprint_bytes: 7 * GIB }),
    'research · low · 7 GiB',
  );
  assert.equal(
    candidateFacts({ kind: 'dispatch', tier: 'normal', footprint_bytes: 9.5 * GIB, run_next: true }),
    'dispatch · normal · 9.5 GiB · Run next',
  );
});

test('gale-capacity-detail lists the split, the candidates in walk order and Pause all', async () => {
  await import('../web/components/gale-capacity-detail.js');
  const { GaleCapacityDetail } = await import('../web/components/gale-capacity-detail.js');
  const el = new GaleCapacityDetail();
  el.connectedCallback();
  const es = FakeEventSource.all.at(-1);
  const candidates = [
    {
      position: 1, consumer: 'api', issue: 4, title: 'Fix it', kind: 'dispatch', tier: 'high',
      footprint_bytes: 7 * GIB, run_next: false,
      verdict: { code: 'capacity', sentence: 'Waits for Capacity: needs 7 GiB, 3 GiB free.' },
    },
  ];
  es.emit('status', { version: '0', schema: 7, paused: false, hosts: [host({ used_bytes: 28 * GIB, candidates })] }, '10');
  const html = el.shadowRoot.innerHTML;
  assert.match(html, /Free/);
  assert.match(html, /api#4/);
  assert.match(html, /Waits for Capacity: needs 7 GiB, 3 GiB free\./);
  assert.match(html, /dispatch · high · 7 GiB/);
  assert.match(html, /Pause all/);

  es.emit('status', { version: '0', schema: 7, paused: true, hosts: [host({ candidates: [] })] }, '11');
  assert.match(el.shadowRoot.innerHTML, /Resume all/);
  assert.match(el.shadowRoot.innerHTML, /No candidates/);
  el.disconnectedCallback();
});
