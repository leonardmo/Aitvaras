// Springs are the one motion primitive every platform shares. A spring is
// { response, dampingFraction }:
//   response         seconds for one undamped oscillation (how quick it feels)
//   dampingFraction  1 = no overshoot, < 1 = a little bounce
// Platform mapping (no hand-tuning per platform):
//   SwiftUI  .spring(response:dampingFraction:)
//   Compose  spring(dampingRatio = dampingFraction, stiffness = (2π / response)²)
//   Web      linear() easing sampled from the same curve, over settle() seconds
// This file is plain JS so the build and the catalog page use the same math.

// Position (0 → 1) of a unit-mass spring released from 0 toward 1 at time t.
export function springAt({ response, dampingFraction: z }, t) {
  const w = (2 * Math.PI) / response;
  if (z >= 1) return 1 - Math.exp(-w * t) * (1 + w * t);
  const wd = w * Math.sqrt(1 - z * z);
  return 1 - Math.exp(-z * w * t) * (Math.cos(wd * t) + ((z * w) / wd) * Math.sin(wd * t));
}

// Seconds until the spring stays within 0.1% of its target.
export function settle(spring) {
  const step = 1 / 240;
  let last = 0;
  for (let t = 0; t < 10; t += step) if (Math.abs(1 - springAt(spring, t)) > 0.001) last = t;
  return Math.ceil((last + step) * 100) / 100;
}

// CSS linear() easing that follows the spring over settle() seconds.
export function cssLinear(spring, points = 48) {
  const total = settle(spring);
  const stops = [];
  for (let i = 0; i <= points; i++) {
    const v = i === points ? 1 : springAt(spring, (total * i) / points);
    stops.push(Number(v.toFixed(4)));
  }
  return `linear(${stops.join(', ')})`;
}
