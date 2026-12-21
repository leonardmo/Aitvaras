// Counts hard-coded sizes, radii, durations and system colors in the Mac
// app's UI code and fails when a file has more than its baseline
// (docs/features/design-system.md: apps never hard-code; DS39). The
// baseline only goes down: lower it with `--update` after removing some.
//
//   node scripts/hardcoded.mjs           check
//   node scripts/hardcoded.mjs --update  write the current counts
import { readFileSync, readdirSync, statSync, writeFileSync } from 'node:fs';
import { join, relative } from 'node:path';

const root = new URL('../..', import.meta.url).pathname;
const ui = join(root, 'apps/macos/AitvarasMac/Sources/AitvarasMacUI');
const baselineFile = join(root, 'design/hardcoded-baseline.json');

// A literal number where a token belongs, or a system color.
export const patterns = [
  /\.system\(size:\s*\d/g,
  /cornerRadius:\s*\d/g,
  /\.padding\((?:\.\w+,\s*)?(?:[1-9]|0\.\d)/g,
  /\.frame\((?:width|height|minWidth|maxWidth|minHeight|maxHeight):\s*\d+(?:\.\d+)?\s*[,)]/g,
  // Zero isn't a design value: `spacing: 0` stays.
  /spacing:\s*(?:[1-9]|0\.\d)/g,
  /duration:\s*\d/g,
  /\.opacity\(0?\.\d/g,
  /\b(?:Color|NSColor)\.(?:red|green|blue|orange|yellow|white|black|gray|secondary|accentColor|controlAccentColor)\b/g,
  /\.foregroundStyle\(\.(?:red|green|blue|orange|white|black|secondary|tertiary)\)/g,
  /\.regularMaterial|\.thinMaterial|\.ultraThinMaterial/g,
];

export function count(text) {
  const code = text
    .split('\n')
    .filter((line) => !line.trim().startsWith('//'))
    .join('\n');
  return patterns.reduce((sum, pattern) => sum + (code.match(pattern) ?? []).length, 0);
}

function files(dir) {
  return readdirSync(dir).flatMap((name) => {
    const path = join(dir, name);
    if (statSync(path).isDirectory()) return name === 'Gallery' ? [] : files(path);
    return name.endsWith('.swift') ? [path] : [];
  });
}

function current() {
  const counts = {};
  for (const file of files(ui).sort()) {
    const n = count(readFileSync(file, 'utf8'));
    if (n > 0) counts[relative(ui, file)] = n;
  }
  return counts;
}

if (process.argv[1] === new URL(import.meta.url).pathname) {
  const now = current();
  if (process.argv.includes('--update')) {
    writeFileSync(baselineFile, JSON.stringify(now, null, 2) + '\n');
    console.log(`hard-coded values: baseline written (${Object.values(now).reduce((a, b) => a + b, 0)})`);
  } else {
    const baseline = JSON.parse(readFileSync(baselineFile, 'utf8'));
    const worse = Object.entries(now).filter(([file, n]) => n > (baseline[file] ?? 0));
    const total = Object.values(now).reduce((a, b) => a + b, 0);
    if (worse.length) {
      for (const [file, n] of worse) {
        console.error(`${file}: ${n} hard-coded values, baseline ${baseline[file] ?? 0}. Use tokens.`);
      }
      process.exit(1);
    }
    console.log(`hard-coded values: ${total}, none new`);
  }
}
