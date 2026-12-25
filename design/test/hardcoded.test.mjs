import assert from 'node:assert/strict';
import { test } from 'node:test';
import { count, worse } from '../scripts/hardcoded.mjs';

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

test('Android: literal dp, sp, times, alphas and colors count; tokens, zero and comments do not', () => {
  const android = (text) => count(text, 'android');
  assert.equal(android('Modifier.padding(horizontal = 14.dp, vertical = 0.5.dp)'), 2);
  assert.equal(android('Modifier.offset(4.dp, (-3).dp)'), 2);
  assert.equal(android('RoundedCornerShape(T.Radius.lg + 4.dp)'), 1);
  assert.equal(android('fontSize = 13.sp'), 1);
  assert.equal(android('tween(200) + tween(durationMillis = 90)'), 2);
  assert.equal(android('tween(T.Duration.fast, 0, T.Easing.out)'), 0);
  assert.equal(android('ink.copy(alpha = 0.7f)'), 1);
  assert.equal(android('Color(0xFF112233) to Color.White'), 2);
  assert.equal(android('Modifier.padding(T.Space.sm).height(0.dp).size(size.dp)'), 0);
  assert.equal(android('copy(alpha = 0f) to Color.Transparent'), 0);
  assert.equal(android('// 12.dp in a comment'), 0);
});

test('a file above its baseline is named with both numbers', () => {
  assert.deepEqual(worse({ 'Dock.kt': 3, 'Root.kt': 1 }, { 'Dock.kt': 3, 'Root.kt': 2 }, 'android'), []);
  const [grown, added] = worse({ 'Dock.kt': 4, 'New.kt': 1 }, { 'Dock.kt': 3 }, 'android');
  assert.match(grown, /android\/ui\/Dock\.kt: 4 hard-coded values, baseline 3\. Use the tokens/);
  assert.match(added, /New\.kt: 1 hard-coded values, baseline 0/);
});
