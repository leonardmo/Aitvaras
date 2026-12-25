// Counts hard-coded sizes, radii, durations and system colors in each app's
// UI code and fails when a file has more than its baseline
// (docs/features/design-system.md: apps never hard-code; DS39). The
// baselines only go down: lower them with `--update` after removing some.
//
//   node scripts/hardcoded.mjs           check
//   node scripts/hardcoded.mjs --update  write the current counts
import { readFileSync, readdirSync, realpathSync, statSync, writeFileSync } from 'node:fs';
import { join, relative } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = fileURLToPath(new URL('../..', import.meta.url));

// One entry per app. `patterns` find a literal number where a token belongs,
// or a system color. Zero isn't a design value: it never counts.
export const apps = {
  mac: {
    ui: 'apps/macos/AitvarasMac/Sources/AitvarasMacUI',
    extension: '.swift',
    skip: ['Gallery'],
    baseline: 'design/hardcoded-baseline.json',
    patterns: [
      /\.system\(size:\s*\d/g,
      /cornerRadius:\s*\d/g,
      /\.padding\((?:\.\w+,\s*)?(?:[1-9]|0\.\d)/g,
      /\.frame\((?:width|height|minWidth|maxWidth|minHeight|maxHeight):\s*\d+(?:\.\d+)?\s*[,)]/g,
      /spacing:\s*(?:[1-9]|0\.\d)/g,
      /duration:\s*\d/g,
      /\.opacity\(0?\.\d/g,
      /\b(?:Color|NSColor)\.(?:red|green|blue|orange|yellow|white|black|gray|secondary|accentColor|controlAccentColor)\b/g,
      /\.foregroundStyle\(\.(?:red|green|blue|orange|white|black|secondary|tertiary)\)/g,
      /\.regularMaterial|\.thinMaterial|\.ultraThinMaterial/g,
    ],
  },
  android: {
    ui: 'apps/android/app/src/main/kotlin/app/aitvaras/android/ui',
    extension: '.kt',
    skip: [],
    baseline: 'design/hardcoded-baseline.android.json',
    patterns: [
      // 12.dp, 0.5.dp, (-3).dp, 13.sp; also T.Space.sm + 4.dp.
      /(?<![\w.])\(?-?(?:0?\.\d+|[1-9]\d*(?:\.\d+)?)f?\)?\.(?:dp|sp)\b/g,
      // A time or a delay as a number, in any argument.
      /\btween(?:<\w+>)?\((?:[^()\n]|\([^()\n]*\))*?(?<![\w.])[1-9]\d*\b(?!\.)/g,
      /\bspring\(\s*(?:\w+\s*=\s*)?\d/g,
      /\bCubicBezierEasing\(/g,
      /\balpha\s*=\s*(?:if\s*\((?:[^()\n]|\([^()\n]*\))*\)\s*)?0?\.\d/g,
      /\.alpha\(\s*0?\.\d/g,
      /\bColor\(\s*0x/gi,
      /\bColor\.(?:Red|Green|Blue|Yellow|Cyan|Magenta|White|Black|Gray|LightGray|DarkGray)\b/g,
    ],
  },
};

export function count(text, app = 'mac') {
  const code = text
    .split('\n')
    .filter((line) => !line.trim().startsWith('//'))
    .join('\n');
  return apps[app].patterns.reduce((sum, pattern) => sum + (code.match(pattern) ?? []).length, 0);
}

function files(dir, { extension, skip }) {
  return readdirSync(dir).flatMap((name) => {
    const path = join(dir, name);
    if (statSync(path).isDirectory()) return skip.includes(name) ? [] : files(path, { extension, skip });
    return name.endsWith(extension) ? [path] : [];
  });
}

function current(name) {
  const app = apps[name];
  const ui = join(root, app.ui);
  const counts = {};
  for (const file of files(ui, app).sort()) {
    const n = count(readFileSync(file, 'utf8'), name);
    if (n > 0) counts[relative(ui, file)] = n;
  }
  return counts;
}

// The files with more hard-coded values than their baseline, as messages.
export function worse(now, baseline, app) {
  return Object.entries(now)
    .filter(([file, n]) => n > (baseline[file] ?? 0))
    .map(([file, n]) => `${apps[app].ui}/${file}: ${n} hard-coded values, baseline ${baseline[file] ?? 0}. Use the tokens in design/generated.`);
}

// Resolved, so a path through a symlink still runs the check.
if (process.argv[1] && realpathSync(process.argv[1]) === fileURLToPath(import.meta.url)) {
  let failed = false;
  for (const [name, app] of Object.entries(apps)) {
    const now = current(name);
    const total = Object.values(now).reduce((a, b) => a + b, 0);
    const file = join(root, app.baseline);
    if (process.argv.includes('--update')) {
      writeFileSync(file, JSON.stringify(now, null, 2) + '\n');
      console.log(`hard-coded values, ${name}: baseline written (${total})`);
      continue;
    }
    const problems = worse(now, JSON.parse(readFileSync(file, 'utf8')), name);
    for (const problem of problems) console.error(problem);
    if (problems.length) failed = true;
    else console.log(`hard-coded values, ${name}: ${total}, none new`);
  }
  if (failed) process.exit(1);
}
