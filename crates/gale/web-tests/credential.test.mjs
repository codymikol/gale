// The gale credential's logic for Settings → GitHub and the first run
// (R-WEB-5, R-WEB-9, G-3). Run by `cargo test --test web_js`.
import { test } from 'node:test';
import assert from 'node:assert/strict';

const { sourceText, statusText, changeFor, firstRunStep, RATE_LIMIT_WARNING } =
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

test('the rate-limit warning says a Token is one shared budget', () => {
  assert.match(RATE_LIMIT_WARNING, /share one GitHub rate limit/);
});
