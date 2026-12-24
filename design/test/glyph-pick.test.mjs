import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { nextGlyph, resolveGlyph, pickInstruction } from '../scripts/glyph-pick.mjs';

const set = JSON.parse(readFileSync(new URL('../glyphs.json', import.meta.url)));

test('a new chat takes the agent\'s pick after the first exchange', () => {
  assert.equal(nextGlyph({ current: null, proposal: 'hiking', reason: 'firstExchange' }, set), 'hiking');
});

test('spelling of case and separators does not matter', () => {
  assert.equal(resolveGlyph(' Pull Request ', set), 'pullRequest');
  assert.equal(resolveGlyph('pull_request', set), 'pullRequest');
  assert.equal(resolveGlyph('BUG', set), 'bug');
});

test('anything outside the set falls back to the chat bubble', () => {
  for (const bad of ['rocket', '', null, undefined, '🐞', 'bug; rm -rf /', 'a'.repeat(500)]) {
    assert.equal(nextGlyph({ current: null, proposal: bad, reason: 'firstExchange' }, set), set.fallback);
  }
});

test('an agent gets neither the plain bubble nor a project\'s folder', () => {
  for (const name of [set.fallback, 'folder', 'Folder']) assert.equal(resolveGlyph(name, set), null);
});

test('once set, the glyph never changes on its own', () => {
  assert.equal(nextGlyph({ current: 'bug', proposal: 'chart', reason: 'firstExchange' }, set), 'bug');
  assert.equal(nextGlyph({ current: 'bug', proposal: 'chart', reason: 'topicDrift' }, set), 'bug');
});

test('the user, or the agent when asked, can change it', () => {
  assert.equal(nextGlyph({ current: 'bug', proposal: 'chart', reason: 'requested' }, set), 'chart');
});

test('a bad requested name keeps the current glyph', () => {
  assert.equal(nextGlyph({ current: 'bug', proposal: 'rocket', reason: 'requested' }, set), 'bug');
});

test('the agent instruction lists every glyph a chat can get once', () => {
  const lines = pickInstruction(set).split('\n').slice(1);
  const names = new Set(lines.map((l) => l.split(':')[0]));
  assert.equal(lines.length, names.size);
  assert.equal(names.size, set.glyphs.length - 2);
  assert.ok(!names.has(set.fallback) && !names.has('folder'));
});

test('the fallback is in the set', () => {
  assert.ok(set.glyphs.some((g) => g.name === set.fallback));
});
