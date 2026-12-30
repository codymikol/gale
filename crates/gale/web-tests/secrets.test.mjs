// The Settings → Secrets tab's logic (R-WEB-5, R-SEC-4) and panel routes
// (R-WEB-4). Run by `cargo test --test web_js`.
import { test } from 'node:test';
import assert from 'node:assert/strict';

const { parseRoute, SETTINGS_TABS } = await import('../web/routes.js');
const secrets = await import('../web/secrets.js');
const { sourceText, statusText, changeFor, ago } = secrets;

test('settings routes land on their tab, defaulting to the first', () => {
  assert.deepEqual(parseRoute('#settings=secrets'), { name: 'settings', tab: 'secrets' });
  assert.deepEqual(parseRoute('#settings=nope'), { name: 'settings', tab: 'forges' });
  assert.deepEqual(SETTINGS_TABS.map(([id]) => id), ['forges', 'secrets', 'capacity', 'history', 'browser']);
});

test('the Forges tab can name the Forge it opens on, and stored notices still reach it', () => {
  assert.deepEqual(parseRoute('#settings=forges&forge=github'), { name: 'settings', tab: 'forges', forge: 'github' });
  assert.deepEqual(parseRoute('#settings=github'), { name: 'settings', tab: 'forges' });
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

// Per-Consumer Secrets (R-SEC-1, R-SEC-6, R-WEB-4, R-WEB-5).

test('a Consumer’s calls go to its own Secrets', async () => {
  const calls = [];
  globalThis.fetch = async (url, init) => {
    calls.push([init.method, url]);
    if (init.method === 'DELETE') return { ok: true, status: 204, json: async () => null };
    return { ok: true, status: 200, json: async () => ({}) };
  };
  await secrets.save({ name: 'GH_TOKEN', body: { command: 'x' } }, 'my api');
  await secrets.test('GH_TOKEN', 'api');
  await secrets.refresh('GH_TOKEN', 'api');
  await secrets.remove('GH_TOKEN', 'api');
  assert.deepEqual(calls, [
    ['PUT', '/api/consumers/my%20api/secrets/GH_TOKEN'],
    ['POST', '/api/consumers/api/secrets/GH_TOKEN/test'],
    ['POST', '/api/consumers/api/secrets/GH_TOKEN/refresh'],
    ['DELETE', '/api/consumers/api/secrets/GH_TOKEN'],
  ]);
  assert.equal(secrets.scopeKey(null), 'gale');
  assert.equal(secrets.scopeKey('api'), 'consumer:api');
});

const own = { name: 'ANTHROPIC_API_KEY', kind: 'command', command: 'op read k', status: 'failed', reason: 'exit 1' };
const extra = { name: 'EXTRA', kind: 'value', value_set_at: '2026-12-17T11:00:00.000Z', status: 'ok' };

test('a Consumer lists each name it uses, its own and inherited ones, then its extra own entries', () => {
  const rows = secrets.consumerRows(
    ['GH_TOKEN', 'CLAUDE_CODE_OAUTH_TOKEN', 'ANTHROPIC_API_KEY'],
    [own, extra],
    [],
    [cmd],
  );
  assert.deepEqual(rows.map((r) => [r.name, r.from]), [
    ['GH_TOKEN', 'forge'],
    ['CLAUDE_CODE_OAUTH_TOKEN', 'unset'],
    ['ANTHROPIC_API_KEY', 'own'],
    ['EXTRA', 'own'],
  ]);
  assert.equal(rows[0].entry, cmd);
  assert.equal(rows[1].entry, null);
  assert.equal(rows[2].entry, own);
});

test('the Forge credential is the Consumer’s own GH_TOKEN, else the Forge’s, else none', () => {
  const ownToken = { name: 'GH_TOKEN', kind: 'value', status: 'ok' };
  assert.equal(secrets.forgeCredential([ownToken], [cmd]).from, 'own');
  assert.match(secrets.forgeCredential([ownToken], [cmd]).text, /its own GH_TOKEN Secret/i);
  assert.equal(secrets.forgeCredential([own], [cmd]).from, 'forge');
  assert.match(secrets.forgeCredential([own], [cmd]).text, /^The GitHub Forge’s GH_TOKEN Secret\.$/);
  assert.equal(secrets.forgeCredential([], []).from, 'none');
});

test('the App\'s installation goes between the Consumer\'s own GH_TOKEN and the Forge\'s', () => {
  const ownToken = { name: 'GH_TOKEN', kind: 'value', status: 'ok' };
  const app = { owner: 'acme', bot: 'gale-bot[bot]' };
  assert.equal(secrets.forgeCredential([ownToken], [cmd], app).from, 'own');
  const viaApp = secrets.forgeCredential([own], [cmd], app);
  assert.equal(viaApp.from, 'app');
  assert.equal(viaApp.text, 'The GitHub App’s installation for acme: its Runs push as gale-bot[bot].');
  assert.equal(secrets.forgeCredential([own], [cmd], null).from, 'forge');
});

test('Settings lists the Consumers that have their own entries', () => {
  const snapshots = [
    { scope: 'gale', entries: [cmd] },
    { scope: 'consumer:web', entries: [own] },
    { scope: 'consumer:api', entries: [own, extra] },
    { scope: 'consumer:empty', entries: [] },
  ];
  assert.deepEqual(secrets.consumersWithOwn(snapshots), [
    { consumer: 'api', names: ['ANTHROPIC_API_KEY', 'EXTRA'] },
    { consumer: 'web', names: ['ANTHROPIC_API_KEY'] },
  ]);
});

test('the GitHub Forge’s calls go to its own Secrets', async () => {
  const calls = [];
  globalThis.fetch = async (url, init) => {
    calls.push([init.method, url]);
    if (init.method === 'DELETE') return { ok: true, status: 204, json: async () => null };
    return { ok: true, status: 200, json: async () => ({}) };
  };
  await secrets.save({ name: 'GH_TOKEN', body: { command: 'x' } }, secrets.GITHUB);
  await secrets.test('GH_TOKEN', secrets.GITHUB);
  await secrets.refresh('GH_TOKEN', secrets.GITHUB);
  await secrets.remove('GH_TOKEN', secrets.GITHUB);
  assert.deepEqual(calls, [
    ['PUT', '/api/forges/github/secrets/GH_TOKEN'],
    ['POST', '/api/forges/github/secrets/GH_TOKEN/test'],
    ['POST', '/api/forges/github/secrets/GH_TOKEN/refresh'],
    ['DELETE', '/api/forges/github/secrets/GH_TOKEN'],
  ]);
  assert.equal(secrets.scopeKey(secrets.GITHUB), 'forge:github');
});

test('an inherited forge token comes from the GitHub Forge, never gale', () => {
  const forgejo = { ...cmd, name: 'FORGEJO_TOKEN' };
  const other = { ...cmd, name: 'API_KEY' };
  const rows = secrets.consumerRows(['GH_TOKEN', 'FORGEJO_TOKEN', 'API_KEY'], [], [cmd, forgejo, other], []);
  assert.deepEqual(rows.map((r) => [r.name, r.from]), [
    ['GH_TOKEN', 'unset'],
    ['FORGEJO_TOKEN', 'unset'],
    ['API_KEY', 'gale'],
  ]);
  const forgeToken = { ...cmd };
  const [viaForge] = secrets.consumerRows(['GH_TOKEN'], [], [], [forgeToken]);
  assert.equal(viaForge.from, 'forge');
  assert.equal(viaForge.entry, forgeToken);
});

test('an inherited row says where it comes from', () => {
  assert.equal(secrets.inheritedFrom('gale'), 'gale-wide');
  assert.equal(secrets.inheritedFrom('forge'), 'GitHub Forge');
  assert.equal(secrets.inheritedFrom('own'), null);
  assert.equal(secrets.inheritedFrom('unset'), null);
});

test('the Forge’s list is its GH_TOKEN row alone, set or not', () => {
  assert.deepEqual(secrets.forgeRows([]), [{ name: 'GH_TOKEN', from: 'unset', entry: null }]);
  assert.deepEqual(secrets.forgeRows([cmd]), [{ name: 'GH_TOKEN', from: 'own', entry: cmd }]);
});

const leftover = { ...cmd, not_used: 'Not used: a forge token lives on its Forge' };

test('a leftover gale-wide forge token says it is not used and can only be deleted', () => {
  assert.equal(statusText(leftover), 'Not used: a forge token lives on its Forge');
  assert.deepEqual(secrets.rowActions({ name: 'GH_TOKEN', from: 'own', entry: leftover }), ['delete']);
  assert.deepEqual(secrets.rowActions({ name: 'GH_TOKEN', from: 'own', entry: cmd }), ['test', 'edit']);
  assert.deepEqual(secrets.rowActions({ name: 'X', from: 'gale', entry: cmd }), ['override']);
  assert.deepEqual(secrets.rowActions({ name: 'GH_TOKEN', from: 'forge', entry: cmd }), ['override']);
  assert.deepEqual(secrets.rowActions({ name: 'X', from: 'unset', entry: null }), ['set']);
});
