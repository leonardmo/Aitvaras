#!/usr/bin/env node
// The Mac app's icon (components/dragon-mark.md), built from the head
// artwork and the palette. Xcode turns the .icon bundle into every size. The
// catalog's browser tab shows the same picture.
//
//   node scripts/app-icon.mjs   writes ../apps/macos/App/AppIcon.icon and
//                               catalog/assets/favicon.svg
import { readFile, writeFile, mkdir } from 'node:fs/promises';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = join(dirname(fileURLToPath(import.meta.url)), '..');
const out = join(root, '../apps/macos/App/AppIcon.icon');
const { palette } = JSON.parse(await readFile(join(root, 'tokens/palette.tokens.json'), 'utf8'));
const { amber, orange, red } = palette.ember;
const head = await readFile(join(root, 'catalog/assets/dragon/head.svg'), 'utf8');
const side = Number(head.match(/viewBox="0 0 (\d+)/)[1]);
const art = head.replace(/^<svg[^>]*>|<\/svg>\s*$/g, '').replaceAll('currentColor', 'url(#ember)');

// The head fills the tile, moved left by a tenth: the face keeps a margin
// and the mane runs off the edge.
const svg = `<svg xmlns="http://www.w3.org/2000/svg" width="1024" height="1024" viewBox="0 0 1024 1024">
<defs><linearGradient id="ember" gradientUnits="userSpaceOnUse" x1="0" y1="0" x2="${side}" y2="${side}">
<stop offset="0" stop-color="${amber.$value}"/><stop offset="0.5" stop-color="${orange.$value}"/><stop offset="1" stop-color="${red.$value}"/>
</linearGradient></defs>
<g transform="translate(-102.4 0) scale(${(1024 / side).toFixed(5)})">${art}</g>
</svg>
`;
const channels = palette.brand.night.$value.match(/[0-9a-f]{2}/gi).map((c) => (parseInt(c, 16) / 255).toFixed(5));
const night = { solid: `srgb:${channels.join(',')},1.00000` };
const icon = {
  // Night in dark mode too; left out, macOS would make it black.
  'fill-specializations': [{ value: night }, { appearance: 'dark', value: night }],
  groups: [
    {
      layers: [{ 'image-name': 'dragon.svg', name: 'dragon', glass: false }],
      shadow: { kind: 'none', opacity: 0 },
      specular: false,
      translucency: { enabled: false, value: 0 },
    },
  ],
  'supported-platforms': { squares: ['macOS'] },
};
await mkdir(join(out, 'Assets'), { recursive: true });
await writeFile(join(out, 'Assets/dragon.svg'), svg);
await writeFile(join(out, 'icon.json'), `${JSON.stringify(icon, null, 2)}\n`);

const tile = `<clipPath id="tile"><rect width="1024" height="1024" rx="229"/></clipPath>`;
const favicon = svg
  .replace('<defs>', `<defs>${tile}`)
  .replace('<g transform', `<g clip-path="url(#tile)"><rect width="1024" height="1024" fill="${palette.brand.night.$value}"/><g transform`)
  .replace('</g>\n</svg>', '</g></g>\n</svg>');
await writeFile(join(root, 'catalog/assets/favicon.svg'), favicon);
