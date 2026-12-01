// Plays motion the way design/motion/choreography.json defines it: springs
// and durations come from the tokens by name, so the catalog moves exactly
// like the spec. Reduce Motion (unless the user opted back in) makes every
// movement instant; color and opacity still change.
import { cssLinear, settle } from '../scripts/spring.mjs';

let lookup = () => undefined;
export function useTokens(get) { lookup = get; }

export function motionOff() {
  const b = document.body.classList;
  if (b.contains('play-anyway')) return false;
  return b.contains('reduce-motion') || matchMedia('(prefers-reduced-motion: reduce)').matches;
}

const spring = (name) => lookup(`spring.${name}`);

// spec: { spring } or { duration, easing }, plus optional delay ("120ms" or
// a spring name, meaning "after that spring settles").
export function timing(spec) {
  let duration;
  let easing;
  if (spec.spring) {
    const s = spring(spec.spring);
    duration = settle(s) * 1000;
    easing = cssLinear(s);
  } else {
    duration = parseFloat(lookup(`duration.${spec.duration ?? 'standard'}`));
    easing = `cubic-bezier(${lookup(`easing.${spec.easing ?? 'standard'}`).join(', ')})`;
  }
  let delay = 0;
  if (spec.delay) delay = /ms$/.test(spec.delay) ? parseFloat(spec.delay) : settle(spring(spec.delay)) * 1000;
  return { duration, easing, delay };
}

export function animate(el, keyframes, spec) {
  const t = timing(spec);
  const moving = keyframes.some((k) => Object.keys(k).some((p) => p !== 'opacity' && p !== 'backgroundColor' && p !== 'color'));
  if (motionOff() && moving) { t.duration = 1; t.delay = 0; }
  return el.animate(keyframes, { ...t, fill: 'both' }).finished.catch(() => {});
}

export const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

// Height from its current value to its natural height (or 0).
export async function animateHeight(el, to, spec) {
  const from = el.getBoundingClientRect().height;
  el.style.height = '';
  const natural = to === 'auto' ? el.scrollHeight : to;
  el.getAnimations().forEach((a) => a.cancel());
  await animate(el, [{ height: `${from}px` }, { height: `${natural}px` }], spec);
  el.getAnimations().forEach((a) => a.cancel());
  el.style.height = to === 'auto' ? '' : `${to}px`;
}
