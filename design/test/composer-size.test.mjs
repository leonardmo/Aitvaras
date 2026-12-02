import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { composerLimits, editorHeight, composerTokens } from '../scripts/composer-size.mjs';

const tokens = JSON.parse(readFileSync(new URL('../generated/catalog/tokens.json', import.meta.url))).tokens;
const t = composerTokens(tokens);

test('an empty composer is one line high', () => {
  assert.equal(editorHeight({ contentHeight: 18, transcriptHeight: 700 }, t), t.editorMin);
});

test('a new chat and a long chat get the same room in the same window', () => {
  // The old app started new chats compact. Nothing about the chat's history
  // is an input; only the transcript height is.
  const tall = 700;
  const newChat = editorHeight({ contentHeight: 400, transcriptHeight: tall }, t);
  const longChat = editorHeight({ contentHeight: 400, transcriptHeight: tall }, t);
  assert.equal(newChat, longChat);
  assert.equal(newChat, Math.round(tall * t.autoGrow));
  assert.ok(newChat > t.autoGrowMin, 'a tall window must not be treated as compact');
});

test('auto-grow follows the window, clamped to its bounds', () => {
  // A very short transcript keeps its reserve; the composer stays one line.
  assert.equal(composerLimits(200, t).autoMax, t.editorMin);
  assert.equal(composerLimits(300, t).autoMax, t.autoGrowMin); // 300 × 0.3 = 90, clamped up to 94
  assert.equal(composerLimits(2000, t).autoMax, t.autoGrowMax);
  const mid = composerLimits(800, t).autoMax;
  assert.ok(mid > t.autoGrowMin && mid < t.autoGrowMax);
});

test('short text never grows past its own height', () => {
  assert.equal(editorHeight({ contentHeight: 60, transcriptHeight: 900 }, t), 60);
});

test('dragging the grip goes beyond auto-grow but keeps the transcript visible', () => {
  const h = 800;
  assert.equal(editorHeight({ contentHeight: 50, manualHeight: 500, transcriptHeight: h }, t), 500);
  assert.equal(editorHeight({ contentHeight: 50, manualHeight: 5000, transcriptHeight: h }, t), h - t.transcriptReserve);
});

test('garbage input stays inside the limits', () => {
  assert.equal(editorHeight({ contentHeight: -40, transcriptHeight: 700 }, t), t.editorMin);
  assert.equal(editorHeight({ contentHeight: 300, manualHeight: -10, transcriptHeight: 700 }, t), t.editorMin);
  assert.equal(editorHeight({ contentHeight: 300, transcriptHeight: 0 }, t), t.editorMin);
});
