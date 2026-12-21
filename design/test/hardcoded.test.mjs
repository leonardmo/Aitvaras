import assert from 'node:assert/strict';
import { test } from 'node:test';
import { count } from '../scripts/hardcoded.mjs';

test('literal sizes and system colors count; tokens and comments do not', () => {
  assert.equal(count('.font(.system(size: 13))'), 1);
  assert.equal(count('.font(.system(size: AitvarasTokens.Text.body))'), 0);
  assert.equal(count('.padding(12).padding(.horizontal, 4)'), 2);
  assert.equal(count('.padding(AitvarasTokens.Space.sm)'), 0);
  assert.equal(count('.foregroundStyle(.red)'), 1);
  assert.equal(count('.background(.regularMaterial)'), 1);
  assert.equal(count('// .padding(12) in a comment'), 0);
  assert.equal(count('.frame(width: 32, height: 18)'), 1);
  assert.equal(count('VStack(spacing: 0) { }.padding(0)'), 0);
});
