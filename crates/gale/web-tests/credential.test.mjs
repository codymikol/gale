// The gale credential's logic for Settings → GitHub and the first run
// (R-WEB-5, R-WEB-9, G-3). Run by `cargo test --test web_js`.
import { test } from 'node:test';
import assert from 'node:assert/strict';

const {
  sourceText, statusText, changeFor, firstRunStep, RATE_LIMIT_WARNING,
  installationRows, uncoveredOwners, appForge, kindText,
} =
  await import('../web/credential.js');

const now = Date.parse('2026-12-20T12:00:00Z');
const fromGh = { kind: 'token', from: 'command', command: 'gh auth token', status: 'ok' };

test('the credential shows its Command, or when its Value was set', () => {
  assert.equal(sourceText(fromGh, now), 'gh auth token');
  assert.equal(
    sourceText({ kind: 'token', from: 'value', value_set_at: '2026-12-20T10:00:00.000Z' }, now),
    'Value, set 2 hours ago',
  );
  assert.equal(sourceText({ kind: null, status: 'missing' }, now), 'None');
});

test('status reads as words, with gale\'s reason for a failure', () => {
  assert.equal(statusText(fromGh), 'Working');
  assert.equal(statusText({ status: 'failed', reason: 'exit 1' }), 'Failed: exit 1');
  assert.equal(statusText({ status: 'untested' }), 'Not tested yet');
  assert.equal(statusText({ status: 'missing' }), 'Not set');
});

test('the empty app asks for a working credential before Add Consumer', () => {
  assert.equal(firstRunStep(undefined), 'credential');
  assert.equal(firstRunStep({ status: 'missing' }), 'credential');
  assert.equal(firstRunStep({ status: 'failed', reason: 'exit 1' }), 'credential');
  assert.equal(firstRunStep({ status: 'untested' }), 'checking');
  assert.equal(firstRunStep(fromGh), 'add');
});

test('Save changes needs a new Command or a Value', () => {
  assert.equal(changeFor(fromGh, { from: 'command', command: 'gh auth token' }), null);
  assert.equal(changeFor(fromGh, { from: 'command', command: '  ' }), null);
  assert.deepEqual(changeFor(fromGh, { from: 'command', command: ' op read x ' }), { kind: 'token', command: 'op read x' });
  assert.equal(changeFor(fromGh, { from: 'value', value: '' }), null);
  assert.deepEqual(changeFor(fromGh, { from: 'value', value: 'ghp_x' }), { kind: 'token', value: 'ghp_x' });
});

const app = {
  kind: 'app', app_id: 42, from: 'value', value_set_at: '2026-12-20T10:00:00.000Z', status: 'ok',
  bot: 'gale-bot[bot]',
  installations: [{ id: 1001, owner: 'acme', token: 'ok', requests_left: 4990 }],
};
const consumers = [
  { name: 'api', repo: 'acme/api' },
  { name: 'web', repo: 'other/web' },
  { name: 'site', repo: 'Acme/site' },
  { name: 'gone', repo: 'acme/gone', removed: true },
];

test('an App needs its ID, and a key unless it already has one', () => {
  const draft = (d) => ({ kind: 'app', from: 'value', app_id: '42', value: '', command: '', ...d });
  // From a Token, the key is required.
  assert.equal(changeFor(fromGh, draft({})), null);
  assert.deepEqual(changeFor(fromGh, draft({ value: ' KEY ' })), { kind: 'app', app_id: 42, value: 'KEY' });
  assert.deepEqual(
    changeFor(fromGh, draft({ from: 'command', command: 'op read key' })),
    { kind: 'app', app_id: 42, command: 'op read key' },
  );
  assert.equal(changeFor(fromGh, draft({ app_id: 'x', value: 'KEY' })), null);
  // An App keeps its key when only the ID changes.
  assert.equal(changeFor(app, draft({})), null);
  assert.deepEqual(changeFor(app, draft({ app_id: '7' })), { kind: 'app', app_id: 7 });
  assert.deepEqual(changeFor(app, draft({ value: 'NEW' })), { kind: 'app', app_id: 42, value: 'NEW' });
  // Back to a Token.
  assert.deepEqual(changeFor(app, { kind: 'token', from: 'command', command: 'gh auth token' }),
    { kind: 'token', command: 'gh auth token' });
});

test('the installations table counts the Consumers each covers', () => {
  assert.deepEqual(installationRows(app, consumers), [
    { id: 1001, owner: 'acme', consumers: ['api', 'site'], requestsLeft: 4990, token: 'ok', reason: undefined },
  ]);
  assert.deepEqual(uncoveredOwners(app, consumers), [{ owner: 'other', consumers: ['web'] }]);
  assert.deepEqual(installationRows(fromGh, consumers), []);
  assert.deepEqual(uncoveredOwners(fromGh, consumers), []);
  // Not listed yet: nothing is called uncovered.
  assert.deepEqual(uncoveredOwners({ ...app, installations: undefined }, consumers), []);
});

test('an App-backed Consumer pushes as the App\'s bot', () => {
  assert.deepEqual(appForge(app, 'acme/api'), { owner: 'acme', bot: 'gale-bot[bot]' });
  assert.equal(appForge(app, 'other/web'), null);
  assert.equal(appForge(fromGh, 'acme/api'), null);
  assert.equal(kindText(app), 'GitHub App 42');
  assert.equal(kindText(fromGh), 'Token');
  assert.equal(kindText(null), 'None');
});

test('the rate-limit warning says a Token is one shared rate limit', () => {
  assert.match(RATE_LIMIT_WARNING, /share one GitHub rate limit/);
  assert.doesNotMatch(RATE_LIMIT_WARNING, /budget/);
});

test('the credential’s calls go to the GitHub Forge', async () => {
  const calls = [];
  globalThis.fetch = async (url, init) => {
    calls.push([init.method, url]);
    return { ok: true, status: 200, json: async () => ({}) };
  };
  const credential = await import('../web/credential.js');
  await credential.load();
  await credential.save({ kind: 'token', command: 'x' });
  await credential.test();
  await credential.refresh();
  assert.deepEqual(calls, [
    ['GET', '/api/forges/github/credential'],
    ['PUT', '/api/forges/github/credential'],
    ['POST', '/api/forges/github/credential/test'],
    ['POST', '/api/forges/github/credential/refresh'],
  ]);
});
