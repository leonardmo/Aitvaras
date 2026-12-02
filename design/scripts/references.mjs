#!/usr/bin/env node
// Reference screenshots of the app window, rendered from the catalog in both
// appearances at the default and the minimum window size (2x).
//
//   node scripts/references.mjs [--chrome <path>] [--port 4600]
//
// Needs the catalog server running (make catalog) and a Chrome or Chromium.
// Writes catalog/references/<view>-<appearance>-<size>.png.
import { execFileSync } from 'node:child_process';
import { existsSync, mkdirSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = join(dirname(fileURLToPath(import.meta.url)), '..');
const arg = (name, fallback) => { const i = process.argv.indexOf(name); return i > 0 ? process.argv[i + 1] : fallback; };
const port = arg('--port', '4600');
const chrome = arg('--chrome', ['/Applications/Google Chrome.app/Contents/MacOS/Google Chrome', '/usr/bin/chromium', '/usr/bin/google-chrome'].find(existsSync));
if (!chrome) { console.error('No Chrome found; pass --chrome <path>.'); process.exit(1); }

const out = join(root, 'catalog/references');
mkdirSync(out, { recursive: true });
const sizes = { default: [1200, 800], minimum: [800, 500] }; // layout.windowMin*
for (const view of ['chat', 'aitvaras']) {
  for (const theme of ['light', 'dark']) {
    for (const [size, [w, h]] of Object.entries(sizes)) {
      const file = join(out, `${view}-${theme}-${size}.png`);
      execFileSync(chrome, ['--headless=new', '--hide-scrollbars', '--force-device-scale-factor=2', `--window-size=${w},${h}`,
        '--virtual-time-budget=4000', `--screenshot=${file}`, `http://127.0.0.1:${port}/catalog/?ref=${view}&theme=${theme}`], { stdio: 'ignore' });
      console.log(`wrote design/catalog/references/${view}-${theme}-${size}.png`);
    }
  }
}
