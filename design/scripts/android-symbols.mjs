#!/usr/bin/env node
// Fetches the Material Symbols (Outlined, Apache 2.0) the Android app draws,
// as vector drawables: every chat glyph in design/glyphs.json and the
// interface icons listed here. Run it after adding one, and commit the result.
//
//   node scripts/android-symbols.mjs           fetch what is missing
//   node scripts/android-symbols.mjs --check   fail if one is missing (offline)
import { access, mkdir, readFile, writeFile } from 'node:fs/promises';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = join(dirname(fileURLToPath(import.meta.url)), '..');
const out = join(root, '../apps/android/app/src/main/res/drawable');
const source = 'https://raw.githubusercontent.com/google/material-design-icons/master/symbols/android';
const interfaceIcons = `
  add archive arrow_back arrow_downward arrow_upward attach_file bolt check check_circle chat
  chevron_right close cloud computer content_copy content_paste delete description devices dns edit
  edit_square error expand_less expand_more folder gpp_maybe help history hourglass_empty image info
  link lock memory more_vert notifications pause photo_camera picture_as_pdf qr_code_scanner refresh
  schedule search send settings shield smartphone stop subdirectory_arrow_right swap_horiz terminal
  travel_explore tune unfold_more visibility vital_signs warning wifi_off keyboard_return account_tree
  open_in_new swap_vert fork_right undo dark_mode light_mode
`.trim().split(/\s+/);

const { glyphs } = JSON.parse(await readFile(join(root, 'glyphs.json'), 'utf8'));
const names = [...new Set([...interfaceIcons, ...glyphs.map((g) => g.material)])].sort();
const missing = [];
for (const name of names) {
  await access(join(out, `sym_${name}.xml`)).catch(() => missing.push(name));
}
if (process.argv.includes('--check')) {
  if (missing.length) {
    console.error(`Android symbols missing: ${missing.join(', ')}. Run node design/scripts/android-symbols.mjs.`);
    process.exit(1);
  }
  console.log(`android symbols: all ${names.length} there`);
} else {
  await mkdir(out, { recursive: true });
  const failed = [];
  for (let i = 0; i < missing.length; i += 12) {
    await Promise.all(missing.slice(i, i + 12).map(async (name) => {
      const reply = await fetch(`${source}/${name}/materialsymbolsoutlined/${name}_24px.xml`);
      if (!reply.ok) return failed.push(`${name} (${reply.status})`);
      const xml = (await reply.text()).replace(/\s*android:tint="[^"]*"/, '');
      if (!xml.startsWith('<vector')) return failed.push(`${name} (not a vector)`);
      await writeFile(join(out, `sym_${name}.xml`), xml.endsWith('\n') ? xml : `${xml}\n`);
    }));
  }
  console.log(`android symbols: ${missing.length - failed.length} fetched, ${names.length} in all`);
  if (failed.length) { console.error(`no such symbol: ${failed.join(', ')}`); process.exit(1); }
}
