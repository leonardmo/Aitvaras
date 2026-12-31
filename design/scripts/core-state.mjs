// Finds state of the core that one app shows and another never reads: a new
// field compiles in every app, also in one that ignores it.
//
//   node scripts/core-state.mjs           check
//   node scripts/core-state.mjs --update  remove baseline entries whose gap is gone
//
// The fields are those of the view models' records, read from the generated
// bindings, without the records an app only sends. A gap is a field that some
// app reads and another doesn't. Known gaps are in design/core-state-baseline.json, each with the reason it
// stays, or, for the old ones, the issue that closes it. A new entry with an
// issue instead of a reason fails in scripts/check-both-apps.py, which knows
// the base branch. A gap without an entry fails here, and so does an entry
// whose gap is gone.
//
// This reads source text, not types. It is made to be quiet rather than
// complete, so it does NOT see:
//   - a field that is read but shown wrongly, or read and never drawn;
//   - a field with a name several records share (`title`, `state`) when a
//     file reads that name from something it can't tell apart. That counts
//     as read in the app that may miss it, and not as shown in the other;
//   - enum cases and their values (`TranscriptItem.User(…)`), and fields of
//     the core's other crates;
//   - a field no app reads yet.
import { readFileSync, readdirSync, realpathSync, statSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = fileURLToPath(new URL('../..', import.meta.url));
const generated = 'apps/android/core/src/main/kotlin/uniffi';
export const paths = {
  records: `${generated}/aitvaras_viewmodels/aitvaras_viewmodels.kt`,
  functions: `${generated}/aitvaras_ffi/aitvaras_ffi.kt`,
  baseline: 'design/core-state-baseline.json',
};

// One entry per app; a new platform is a new line. The gallery's samples
// aren't what the app shows.
export const apps = {
  mac: { name: 'Mac', sources: 'apps/macos/AitvarasMac/Sources/AitvarasMacUI', extension: '.swift', skip: ['Gallery'] },
  android: { name: 'Android', sources: 'apps/android/app/src/main/kotlin', extension: '.kt', skip: [] },
};

const code = (text) => text
  .replace(/(^|[\s({,;])\/\*[\s\S]*?\*\//g, '$1') // not the `/*` of "image/*"
  .replace(/(^|\s)\/\/.*$/gm, '$1')
  .replace(/^import .*$/gm, '');

// Adds what lets a file hold a record: `name` is a field, property,
// parameter or function whose type mentions the record.
function add(sources, types, name, declaration) {
  for (const word of declaration.match(/\w+/g) ?? []) if (types.has(word)) sources.get(word).add(name);
}

// The records' fields, and for each record the names it comes from.
export function core(records, functions = '') {
  let fields = [];
  for (const [, type, body] of code(records).matchAll(/^data class (\w+)\s*\(([\s\S]*?)^\)/gm)) {
    for (const [, name, of] of body.matchAll(/\bva[lr] `(\w+)`: ([^\n=]+)/g)) fields.push({ type, name, of });
  }
  // What an app only sends isn't state: a record that functions take, but
  // that no function returns, no listener gets and no other type holds.
  const mentions = (matches) => new Set([...matches].flatMap((m) => m[1].match(/\w+/g) ?? []));
  const calls = code(functions);
  const taken = mentions(calls.matchAll(/\bfun `\w+`\(([^)]*)\)/g));
  const given = mentions([
    ...calls.matchAll(/\bfun `\w+`\([^)]*\) *: *([^\n={]+)/g),
    ...code(records).matchAll(/\bfun `\w+`\(([^)]*)\)/g),
    ...code(records).matchAll(/\bva[lr] `\w+`: ([^\n=]+)/g),
  ]);
  const types = new Set(fields.map((f) => f.type).filter((type) => given.has(type) || !taken.has(type)));
  fields = fields.filter((f) => types.has(f.type));
  const sources = new Map([...types].map((type) => [type, new Set()]));
  for (const [, name, of] of code(records).matchAll(/\bva[lr] `(\w+)`: ([^\n=]+)/g)) add(sources, types, name, of);
  for (const [, name, of] of code(functions).matchAll(/\bfun `(\w+)`\([^)]*\) *: *([^\n={]+)/g)) add(sources, types, name, of);
  return { fields, types, sources };
}

// A name on its own: no member, argument label or call.
const bare = (name) => new RegExp(`(?<![.\\w])${name}\\b(?!\\s*[:=(])`);

// The text from `start`, just after a `{`, to its `}`.
function block(text, start) {
  let end = start;
  for (let depth = 1; depth > 0 && end < text.length; end++) depth += { '{': 1, '}': -1 }[text[end]] ?? 0;
  return text.slice(start, end);
}

// The fields an app reads, as "Record.field": `may` holds all it could read,
// `sure` those that can't be another record's field of the same name. A field
// is missing in an app only when it isn't in `may`, and shown by another only
// when it is in `sure`, so a guess never reports a gap.
export function reads(files, { fields, types, sources: fromCore }) {
  const texts = files.map(code);
  const sources = new Map([...fromCore].map(([type, names]) => [type, new Set(names)]));
  for (const text of texts) {
    for (const [, name, of] of text.matchAll(/\b(\w+)\??: *([\w.[\]<>?, ]+)/g)) add(sources, types, name, of);
    for (const [, name, of] of text.matchAll(/\b(?:val|var|let) +(\w+)([^\n]*)/g)) add(sources, types, name, of);
    for (const [, name, of] of text.matchAll(/\bfunc? +(?:\w+\.)?(\w+)\([^{]*?\)[^{\n]*?(?:->|:) *([\w.[\]<>?]+)/g)) add(sources, types, name, of);
  }
  const named = Map.groupBy(fields, (f) => f.name);
  const [may, sure] = [new Set(), new Set()];
  for (const text of texts) {
    const words = new Set(text.match(/\w+/g));
    const members = new Set([...text.matchAll(/(?:\.|::)(\w+)/g)].map((m) => m[1]));
    const holds = new Map([...types].map((type) => [type, words.has(type) || [...sources.get(type)].some((name) => members.has(name))]));
    // What a name in this file can be: only types written next to it count,
    // so a name that is also bound without one can be anything.
    const declared = new Map();
    for (const [, name, type] of text.matchAll(/\b(\w+): *(?:(?:inout|any|some|@\w+) +)*\[?(?:\w+<)?(?:\w+\.)*(\w+)/g)) declared.set(name, (declared.get(name) ?? new Set()).add(type));
    const untyped = new Set(['it', 'this', 'self', '$0']);
    for (const m of text.matchAll(/\b(?:val|var|let|for)\s+\(?(\w+)(?:,\s*(\w+))?\)?\s*(?:=|in\b|by\b|[,{)\n])|\{\s*(?:\[[^\]]*\]\s*)?\(?(\w+)(?:,\s*(\w+))?\)?\s*(?:->|in\b)/g)) {
      for (const name of m.slice(1)) if (name) untyped.add(name);
    }
    for (const { index, 1: name } of text.matchAll(/(?<=[\w$)\]}\\][?!]*(?:\s*\n\s*[?!]*)?)(?:\.|::)(\w+)\b(?!\s*\()/g)) {
      // The `card` of `card.reason`; what `row.card.reason` reads from is open.
      const receiver = text.slice(Math.max(0, index - 60), index).match(/(?<![.\w$])([\w$]+)[?!]*(?:\s*\n\s*[?!]*)?$/)?.[1];
      const owners = named.get(name) ?? [];
      const known = receiver && !untyped.has(receiver) && declared.get(receiver);
      const possible = owners.filter(({ type }) => (known ? known.has(type) : holds.get(type)));
      for (const { type } of possible) {
        may.add(`${type}.${name}`);
        if (possible.length === 1) sure.add(`${type}.${name}`);
      }
    }
    // In `with(turn) { … }` and the like the fields have no receiver either,
    // and whose they are is open.
    for (const { index, 0: opening } of text.matchAll(/\bwith\s*\([^)]*\)\s*\{|\.(?:run|apply)\s*\{/g)) {
      const inside = block(text, index + opening.length);
      for (const f of fields) if (holds.get(f.type) && bare(f.name).test(inside)) may.add(`${f.type}.${f.name}`);
    }
    // Inside an extension a record's fields have no receiver.
    for (const m of text.matchAll(/\bextension (\w+)\b|\b(?:fun|val) (\w+)\??\.\w/g)) {
      for (const f of fields) {
        if (f.type === (m[1] ?? m[2]) && bare(f.name).test(text)) {
          may.add(`${f.type}.${f.name}`);
          sure.add(`${f.type}.${f.name}`);
        }
      }
    }
  }
  return { may, sure };
}

// { app: [fields another app reads and this one doesn't] }
export function gaps(read) {
  const shown = new Set(Object.values(read).flatMap(({ sure }) => [...sure]));
  return Object.fromEntries(Object.entries(read).map(([app, { may }]) => [app, [...shown].filter((f) => !may.has(f)).sort()]));
}

// Compares the gaps with the baseline. An entry is "Record.field", or the
// record alone while the app reads nothing of it. An entry is settled when the
// app surely reads the field or no other app does any more; a guess leaves it.
export function compare(found, read, fields, baseline) {
  const problems = [];
  const settled = [];
  for (const [app, missing] of Object.entries(found)) {
    const entries = baseline[app] ?? {};
    const whole = (type) => fields.every((f) => f.type !== type || !read[app].sure.has(`${type}.${f.name}`));
    const used = new Set();
    const others = Object.keys(read).filter((id) => id !== app);
    const open = (key) => fields.some((f) => {
      const field = `${f.type}.${f.name}`;
      if (key === f.type ? !whole(key) : key !== field) return false;
      return !read[app].sure.has(field) && others.some((id) => read[id].may.has(field));
    });
    for (const gap of missing) {
      const type = gap.split('.')[0];
      const key = gap in entries ? gap : type in entries && whole(type) ? type : null;
      if (key) used.add(key);
      else problems.push(`${apps[app].name} never reads ${gap}, which another app shows. Show it there too, or add "${gap}" under "${app}" in ${paths.baseline} with the reason it doesn't apply there; an issue for later is refused (AGENTS.md, "One design, every app").`);
    }
    for (const [key, why] of Object.entries(entries)) {
      if (!used.has(key) && !open(key)) {
        settled.push([app, key]);
        problems.push(`${paths.baseline}: "${key}" is no longer a gap of ${apps[app].name}. Remove it: node scripts/core-state.mjs --update (in design/).`);
      } else if (typeof why !== 'string' || !(/#\d+/.test(why) || why.trim().split(/\s+/).length >= 4)) {
        problems.push(`${paths.baseline}: "${key}" under "${app}" needs a reason in a few words.`);
      }
    }
  }
  for (const app of Object.keys(baseline)) if (!(app in found)) problems.push(`${paths.baseline}: unknown app "${app}".`);
  return { problems, settled };
}

function sourcesOf(app) {
  const walk = (dir) => readdirSync(dir).flatMap((name) => {
    const path = join(dir, name);
    if (statSync(path).isDirectory()) return app.skip.includes(name) ? [] : walk(path);
    return name.endsWith(app.extension) ? [readFileSync(path, 'utf8')] : [];
  });
  return walk(join(root, app.sources));
}

// Resolved, so a path through a symlink still runs the check.
if (process.argv[1] && realpathSync(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const text = (path) => readFileSync(join(root, path), 'utf8');
  const state = core(text(paths.records), text(paths.functions));
  const read = Object.fromEntries(Object.entries(apps).map(([id, app]) => [id, reads(sourcesOf(app), state)]));
  // Nothing found means that this script no longer understands the sources.
  for (const [what, size] of [['records in the bindings', state.fields.length], ...Object.entries(read).map(([id, { may }]) => [`fields read by ${id}`, may.size])]) {
    if (size < 100) throw new Error(`only ${size} ${what} found; design/scripts/core-state.mjs can't read them any more`);
  }
  const baseline = JSON.parse(text(paths.baseline));
  const found = gaps(read);
  let { problems, settled } = compare(found, read, state.fields, baseline);
  if (process.argv.includes('--update')) {
    for (const [app, key] of settled) delete baseline[app][key];
    writeFileSync(join(root, paths.baseline), JSON.stringify(baseline, null, 2) + '\n');
    console.log(`core state: ${settled.length} settled entries removed`);
    ({ problems } = compare(found, read, state.fields, baseline));
  }
  for (const problem of problems) console.error(problem);
  if (problems.length) process.exit(1);
  console.log(`core state: ${Object.entries(found).map(([id, list]) => `${list.length} known gaps on ${apps[id].name}`).join(', ')}, none new`);
}
