import assert from 'node:assert/strict';
import { test } from 'node:test';
import { delaySeconds, kotlinMotion, loadTokens, swiftMotion } from '../scripts/build.mjs';
import { settle } from '../scripts/spring.mjs';

const springs = { glide: { response: 0.5, dampingFraction: 1 } };

test('delays are milliseconds, a spring, or a fraction of one', () => {
  assert.equal(delaySeconds(undefined, springs), 0);
  assert.equal(delaySeconds('120ms', springs), 0.12);
  assert.equal(delaySeconds('glide', springs), settle(springs.glide));
  assert.equal(delaySeconds('0.5 × glide', springs), settle(springs.glide) / 2);
});

test('a track becomes a Swift member named after its target and property', async () => {
  const swift = swiftMotion({
    'card.open': {
      description: 'A card opens.', class: 'interface',
      tracks: [{ target: 'card.body', property: 'opacity', from: 0, to: 1, duration: 'fast', easing: 'out', delay: '80ms' }],
    },
  }, await loadTokens());
  assert.match(swift, /public enum Card \{/);
  assert.match(swift, /static let cardBodyOpacity = Track\(target: "card.body", property: \.opacity, from: \.number\(0\), to: \.number\(1\), delay: 0\.08, animation: \.timingCurve\(AitvarasTokens\.Easing\.out, duration: AitvarasTokens\.Duration\.fast\)\.delay\(0\.08\)\)/);
});

test('two tracks for one property of an element are refused', async () => {
  const track = { target: 'card', property: 'opacity', to: 1, spring: 'snappy' };
  const tokens = await loadTokens();
  const twice = { 'card.open': { description: '', class: 'interface', tracks: [track, track] } };
  assert.throws(() => swiftMotion(twice, tokens), /two tracks/);
  assert.throws(() => kotlinMotion(twice, tokens), /two tracks/);
});

test('Kotlin gets the same track, its delay in milliseconds', async () => {
  const kotlin = kotlinMotion({
    'card.open': {
      description: 'A card opens. */', class: 'interface',
      tracks: [
        { target: 'card.body', property: 'opacity', from: 0, to: 1, duration: 'fast', easing: 'out', delay: '80ms' },
        { target: 'card', property: 'frame', to: 'panel', spring: 'snappy', delay: '0.5 × glide' },
      ],
    },
  }, await loadTokens());
  assert.match(kotlin, /object Card \{\n        \/\*\* A card opens\. \* \/ \*\/\n        object Open \{/);
  assert.match(kotlin, /val cardBodyOpacity = Track\(Value\.Number\(0f\), Value\.Number\(1f\), 80, Drive\.Curve\(AitvarasTokens\.Duration\.fast, AitvarasTokens\.Easing\.out\)\)/);
  const wait = Math.round(settle(springs.glide) * 500);
  assert.match(kotlin, new RegExp(`val cardFrame = Track\\(null, Value\\.Named\\("panel"\\), ${wait}, Drive\\.Spring\\(AitvarasTokens\\.Spring\\.snappy\\)\\)`));
});
