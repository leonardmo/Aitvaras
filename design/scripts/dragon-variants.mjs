#!/usr/bin/env node
// Draft size variants of the dragon mark for the catalog (#106), generated
// from the master silhouette so they stay in step with it.
//
//   node scripts/dragon-variants.mjs   writes catalog/assets/dragon/*.svg
//
// - mark:          the master, centered on a square canvas (the master sits
//                  ~2% right of center, which shows as an off-center icon).
// - head:          zoomed 1.3x toward the head; the chosen app icon artwork.
// - headCut:       head only, the master cut to a circle around the head, for
//                  20-32 pt.
// - headCutSmall:  the same, thicker with a larger eye, for 20 pt and below.
// Each also comes mirrored. Thickening is a stroke for now; an approved
// variant gets flattened into a single filled path.
import { readFile, writeFile, mkdir } from 'node:fs/promises';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = join(dirname(fileURLToPath(import.meta.url)), '..');
const out = join(root, 'catalog/assets/dragon');
const master = await readFile(join(root, 'catalog/assets/dragon.svg'), 'utf8');
const d = master.match(/ d="([^"]+)"/s)[1];

// The master uses absolute M, C, L and Z only, so every number pair is a point.
const subpaths = d.split(/(?=M )/).map((s) => s.trim().replace(/\s+/g, ' ')).filter(Boolean);
const points = (s) => { const n = s.match(/-?[\d.]+/g).map(Number); const p = []; for (let i = 0; i < n.length; i += 2) p.push([n[i], n[i + 1]]); return p; };
const mapPoints = (s, f) => { let i = 0; const n = s.match(/-?[\d.]+/g).map(Number); return s.replace(/-?[\d.]+,-?[\d.]+/g, () => { const [x, y] = f(n[i], n[i + 1]); i += 2; return `${x.toFixed(1)},${y.toFixed(1)}`; }); };
const inside = ([x, y], poly) => { let c = false; for (let i = 0, j = poly.length - 1; i < poly.length; j = i++) { const [xi, yi] = poly[i]; const [xj, yj] = poly[j]; if ((yi > y) !== (yj > y) && x < ((xj - xi) * (y - yi)) / (yj - yi) + xi) c = !c; } return c; };
const area = (p) => Math.abs(p.reduce((a, [x1, y1], i) => { const [x2, y2] = p[(i + 1) % p.length]; return a + x1 * y2 - x2 * y1; }, 0) / 2);

const parts = subpaths.map((s) => ({ s, p: points(s) }));
for (const part of parts) part.hole = parts.filter((q) => q !== part && inside(part.p[0], q.p)).length % 2 === 1;
const outer = parts.filter((x) => !x.hole);
const xs = outer.flatMap((x) => x.p.map((q) => q[0]));
const ys = outer.flatMap((x) => x.p.map((q) => q[1]));
const box = { x0: Math.min(...xs), x1: Math.max(...xs), y0: Math.min(...ys), y1: Math.max(...ys) };
const cx = (box.x0 + box.x1) / 2;
const cy = (box.y0 + box.y1) / 2;

// The head's height: the eye sits near y 615.
const HEAD = [880, 600];

function variant({ stroke = 0, dropHolesBelow = 0, eyeScale = 1, mirror = false, zoom = 1 }) {
  const pad = 0.03;
  // zoom > 1 crops toward the head: the canvas shrinks by the zoom and its
  // center moves from the figure's center toward the head, so the head grows
  // and the outer strands run off the edge.
  const side = (Math.max(box.x1 - box.x0, box.y1 - box.y0) + stroke) / zoom;
  const size = side * (1 + 2 * pad);
  const pull = zoom === 1 ? 0 : Math.min(1, (zoom - 1) * 1.6);
  // Keep the whole face: the crop's leading edge stays at the snout tip, so
  // only the mane and neck run off the other edges.
  const fx = zoom === 1 ? cx : box.x1 + stroke / 2 - side / 2;
  const fy = cy + (HEAD[1] - cy) * pull;
  const shift = (x, y) => [(mirror ? fx - x : x - fx) + size / 2, y - fy + size / 2];
  const kept = parts.filter((x) => !(x.hole && area(x.p) < dropHolesBelow));
  const eye = kept.filter((x) => x.hole).sort((a, b) => area(b.p) - area(a.p))[0];
  const path = (list) => list.map((x) => {
    let s = x.s;
    if (x === eye && eyeScale !== 1) {
      const ex = x.p.reduce((a, q) => a + q[0], 0) / x.p.length;
      const ey = x.p.reduce((a, q) => a + q[1], 0) / x.p.length;
      s = mapPoints(s, (px, py) => [ex + (px - ex) * eyeScale, ey + (py - ey) * eyeScale]);
    }
    return mapPoints(s, shift);
  }).join(' ');
  const fill = `<path fill="currentColor" fill-rule="evenodd" d="${path(kept)}"/>`;
  const thick = stroke ? `<path fill="none" stroke="currentColor" stroke-width="${stroke}" stroke-linejoin="round" d="${path(outer)}"/>` : '';
  return `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 ${size.toFixed(0)} ${size.toFixed(0)}" role="img" aria-label="Aitvaras">${thick}${fill}</svg>\n`;
}

const variants = {
  mark: {},
  // The chosen app icon: the head zoomed 1.3x.
  head: { stroke: 16, dropHolesBelow: 2000, eyeScale: 1.2, zoom: 1.3 },
};
await mkdir(out, { recursive: true });

// Head only, cut from the master: the master inside a circle around the
// head, thickened a little. Faithful, but the mane is cut where the circle
// crosses it.
function headCut({ mirror = false, stroke = 18, eyeScale = 1 } = {}) {
  const [hx, hy, r] = [860, 590, 390];
  const size = 2 * r;
  const shift = (x, y) => [(mirror ? hx - x : x - hx) + r, y - hy + r];
  const kept = parts.filter((x) => !(x.hole && area(x.p) < 2000));
  const eye = kept.filter((x) => x.hole).sort((a, b) => area(b.p) - area(a.p))[0];
  const grow = (x) => {
    if (x !== eye || eyeScale === 1) return x.s;
    const ex = x.p.reduce((a, q) => a + q[0], 0) / x.p.length;
    const ey = x.p.reduce((a, q) => a + q[1], 0) / x.p.length;
    return mapPoints(x.s, (px, py) => [ex + (px - ex) * eyeScale, ey + (py - ey) * eyeScale]);
  };
  const d2 = kept.map((x) => mapPoints(grow(x), shift)).join(' ');
  return `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 ${size} ${size}" role="img" aria-label="Aitvaras"><defs><clipPath id="c"><circle cx="${r}" cy="${r}" r="${r}"/></clipPath></defs><g clip-path="url(#c)"><path fill="none" stroke="currentColor" stroke-width="${stroke}" stroke-linejoin="round" d="${outer.map((x) => mapPoints(x.s, shift)).join(' ')}"/><path fill="currentColor" fill-rule="evenodd" d="${d2}"/></g></svg>\n`;
}

for (const mirror of [false, true]) {
  await writeFile(join(out, `headCut${mirror ? '-mirrored' : ''}.svg`), headCut({ mirror }));
  await writeFile(join(out, `headCutSmall${mirror ? '-mirrored' : ''}.svg`), headCut({ mirror, stroke: 34, eyeScale: 1.4 }));
}
for (const [name, opts] of Object.entries(variants)) {
  for (const mirror of [false, true]) {
    const file = `${name}${mirror ? '-mirrored' : ''}.svg`;
    await writeFile(join(out, file), variant({ ...opts, mirror }));
    console.log(`wrote design/catalog/assets/dragon/${file}`);
  }
}
console.log(`master was off center by ${(cx - 627).toFixed(1)} of 1254 horizontally, ${(cy - 627).toFixed(1)} vertically`);
