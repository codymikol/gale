// The one HTML escaper every component uses. Run by `cargo test --test web_js`.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readdirSync, readFileSync } from 'node:fs';

const { esc } = await import('../web/html.js');

test('esc escapes every character that can break out of text or an attribute', () => {
  assert.equal(
    esc(`<a href="x" title='y'>&</a>`),
    '&#60;a href=&#34;x&#34; title=&#39;y&#39;&#62;&#38;&#60;/a&#62;',
  );
});

test('esc turns null and undefined into the empty string', () => {
  assert.equal(esc(null), '');
  assert.equal(esc(undefined), '');
  assert.equal(esc(0), '0');
});

test('no component keeps its own escaper', () => {
  const dir = new URL('../web/components/', import.meta.url);
  for (const file of readdirSync(dir)) {
    const text = readFileSync(new URL(file, dir), 'utf8');
    assert.doesNotMatch(text, /const esc\s*=/, `${file} defines its own esc`);
  }
});
