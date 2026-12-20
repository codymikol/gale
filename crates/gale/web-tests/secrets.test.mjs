// The Settings → Secrets tab's logic (R-WEB-5, R-SEC-4) and panel routes
// (R-WEB-4). Run by `cargo test --test web_js`.
import { test } from 'node:test';
import assert from 'node:assert/strict';

const { parseRoute, SETTINGS_TABS } = await import('../web/routes.js');
const secrets = await import('../web/secrets.js');
const { sourceText, statusText, changeFor, ago } = secrets;

test('settings routes land on their tab, defaulting to the first', () => {
  assert.deepEqual(parseRoute('#settings=secrets'), { name: 'settings', tab: 'secrets' });
  assert.deepEqual(parseRoute('#settings=nope'), { name: 'settings', tab: 'github' });
  assert.deepEqual(SETTINGS_TABS.map(([id]) => id), ['github', 'secrets', 'capacity', 'history', 'browser']);
});

test('other panel routes parse, and no hash means no panel', () => {
  assert.equal(parseRoute(''), null);
  assert.equal(parseRoute('#'), null);
  assert.equal(parseRoute('#bogus=1'), null);
  assert.deepEqual(parseRoute('#issue=api/12&run=01J'), { name: 'issue', consumer: 'api', issue: 12, run: '01J' });
  assert.deepEqual(parseRoute('#consumer=api'), { name: 'consumer', consumer: 'api' });
  assert.deepEqual(parseRoute('#capacity'), { name: 'capacity' });
  assert.deepEqual(parseRoute('#add'), { name: 'add' });
});

const now = Date.parse('2026-12-20T12:00:00Z');

test('an entry shows its Command, or when its Value was set', () => {
  assert.equal(sourceText({ kind: 'command', command: 'gh auth token' }, now), 'gh auth token');
  assert.equal(sourceText({ kind: 'value', value_set_at: '2026-12-17T11:00:00.000Z' }, now), 'Value, set 3 days ago');
  assert.equal(ago('2026-12-20T11:59:30Z', now), 'just now');
  assert.equal(ago('2026-12-20T11:59:00Z', now), '1 minute ago');
  assert.equal(ago('2026-12-20T09:00:00Z', now), '3 hours ago');
});

test('status reads as words, with gale’s reason when it failed', () => {
  assert.equal(statusText({ status: 'ok' }), 'Working');
  assert.equal(statusText({ status: 'failed', reason: 'exit 1' }), 'Failed: exit 1');
  assert.equal(statusText({ status: 'untested' }), 'Not tested');
});

const cmd = { name: 'GH_TOKEN', kind: 'command', command: 'gh auth token', status: 'ok' };
const val = { name: 'API_KEY', kind: 'value', value_set_at: '2026-12-17T11:00:00.000Z', status: 'untested' };

test('an unchanged form has nothing to save', () => {
  assert.equal(changeFor(cmd, { kind: 'command', command: 'gh auth token' }), null);
  assert.equal(changeFor(cmd, { kind: 'command', command: ' gh auth token ' }), null);
  // A Value is never shown, so an empty Value field means "keep it".
  assert.equal(changeFor(val, { kind: 'value', value: '' }), null);
  assert.equal(changeFor(cmd, { kind: 'value', value: '' }), null);
  assert.equal(changeFor(val, { kind: 'command', command: '' }), null);
});

test('a changed form saves only what changed', () => {
  assert.deepEqual(changeFor(cmd, { kind: 'command', command: 'op read x' }), { name: 'GH_TOKEN', body: { command: 'op read x' } });
  assert.deepEqual(changeFor(val, { kind: 'value', value: 'sk-new' }), { name: 'API_KEY', body: { value: 'sk-new' } });
  assert.deepEqual(changeFor(val, { kind: 'command', command: 'pass x' }), { name: 'API_KEY', body: { command: 'pass x' } });
});

test('a new entry needs a valid name and a source', () => {
  assert.equal(changeFor(null, { name: '', kind: 'command', command: 'x' }), null);
  assert.equal(changeFor(null, { name: 'lower', kind: 'command', command: 'x' }), null);
  assert.equal(changeFor(null, { name: 'NEW', kind: 'command', command: '' }), null);
  assert.deepEqual(changeFor(null, { name: ' NEW ', kind: 'command', command: 'x' }), { name: 'NEW', body: { command: 'x' } });
});

test('saving PUTs the change; Test and Delete hit their endpoints', async () => {
  const calls = [];
  globalThis.fetch = async (url, init) => {
    calls.push([init.method, url, init.body]);
    if (init.method === 'DELETE') return { ok: true, status: 204, json: async () => null };
    return { ok: true, status: 200, json: async () => ({ name: 'API_KEY', status: 'ok' }) };
  };
  assert.deepEqual(await secrets.save({ name: 'API_KEY', body: { value: 'sk-x' } }), { name: 'API_KEY', status: 'ok' });
  await secrets.test('API_KEY');
  await secrets.refresh('API_KEY');
  assert.equal(await secrets.remove('API_KEY'), null);
  assert.deepEqual(calls, [
    ['PUT', '/api/secrets/API_KEY', '{"value":"sk-x"}'],
    ['POST', '/api/secrets/API_KEY/test', undefined],
    ['POST', '/api/secrets/API_KEY/refresh', undefined],
    ['DELETE', '/api/secrets/API_KEY', undefined],
  ]);
});

test('an API error surfaces gale’s message', async () => {
  globalThis.fetch = async () => ({
    ok: false,
    status: 400,
    json: async () => ({ error: { code: 'bad_name', message: 'A Secret name is…' } }),
  });
  await assert.rejects(secrets.save({ name: 'X', body: { command: 'y' } }), /A Secret name is…/);
});
