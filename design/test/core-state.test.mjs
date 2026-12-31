import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { cpSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { test } from 'node:test';
import { apps, compare, core, gaps, paths, reads } from '../scripts/core-state.mjs';

// Generated bindings in short: a turn, what stopped it, a worker, an input.
const records = `
data class Turn (
    /**
     * Not: var \`fake\`: kotlin.String
     */
    var \`stuck\`: kotlin.Boolean = false
    ,
    var \`calls\`: kotlin.UInt
){
    companion object
}
data class Stop (
    var \`reason\`: kotlin.String = ""
    ,
    var \`after\`: kotlin.ULong
){
}
data class Worker (
    var \`reason\`: kotlin.String
    ,
    var \`choices\`: List<kotlin.String>
){
}
data class Live (
    var \`stop\`: Stop?
    ,
    var \`turn\`: Turn
){
}
data class Search (
    var \`words\`: kotlin.String
){
}
public interface LiveListener {
    fun \`onLive\`(\`live\`: Live)
    fun \`onWorker\`(\`worker\`: Worker)
}
`;
const functions = `
    suspend fun \`search\`(\`request\`: Search): kotlin.UInt
`;
const state = core(records, functions);
const readBy = (...files) => [...reads(files, state).may].sort();
const surelyBy = (...files) => [...reads(files, state).sure].sort();

test('the fields come from the records, without comments and what an app only sends', () => {
  assert.deepEqual(state.fields.map((f) => `${f.type}.${f.name}`), ['Turn.stuck', 'Turn.calls', 'Stop.reason', 'Stop.after', 'Worker.reason', 'Worker.choices', 'Live.stop', 'Live.turn']);
});

test('a read counts, a comment, an import, a call and an enum case do not', () => {
  assert.deepEqual(readBy('let turn: Turn\nif turn.stuck { }'), ['Turn.stuck']);
  assert.deepEqual(readBy('let live: Live\nlive.turn?.stuck'), ['Live.turn', 'Turn.stuck']);
  assert.deepEqual(readBy('// turn.stuck\n/* turn.stuck */\nimport a.b.stuck\nturn.stuck()\nshow(.stuck)'), []);
  assert.deepEqual(readBy('let rows: [Turn]\nrows.map(\\.stuck)'), ['Turn.stuck']);
  assert.deepEqual(readBy('rows.map(Turn::stuck)'), ['Turn.stuck']);
});

test("another type's field of the same name is no read", () => {
  // The field's name is in one record only, but this isn't that record.
  assert.deepEqual(readBy('fun Row(box: Box) { Text(box.stuck) }'), []);
  assert.deepEqual(readBy('fun Row(box: Box, turn: Turn) { Text(box.stuck); Text(turn.calls) }'), ['Turn.calls']);
});

test('ways of writing a read that hide the type or the receiver', () => {
  assert.deepEqual(readBy('fun A(live: Live) = live.turn\n    ?.stuck'), ['Live.turn', 'Turn.stuck']);
  assert.deepEqual(readBy('func a(turn: inout Turn, stop: any Core.Stop) { show(turn.stuck, stop.reason) }'), ['Stop.reason', 'Turn.stuck']);
  assert.deepEqual(readBy('fun A(turn: Turn) = with(turn) { if (stuck) 1 else 2 }'), ['Turn.stuck']);
  assert.deepEqual(readBy('fun A(turn: Turn) = with(turn) { { 1 } }\\nfun B() = stuck'), []);
  assert.deepEqual(readBy('fun A(live: Live) = live.turn.run { if (stuck) 1 else 2 }'), ['Live.turn', 'Turn.stuck']);
  assert.deepEqual(readBy('val any = "*/*"\nfun A(turn: Turn) = turn.stuck\n/* the end */'), ['Turn.stuck']);
  // The name has a type once, and is something else further down.
  assert.ok(readBy('fun A(stop: Worker) = 1\nfun B(live: Live) = live.stop?.let { stop -> stop.reason }').includes('Stop.reason'));
  // The next line's enum case is no read.
  assert.deepEqual(readBy('let turn: Turn\nshow(turn,\n  .stuck)'), []);
});

test('inside an extension the fields need no receiver', () => {
  assert.deepEqual(readBy('fun Turn.words() = if (stuck) "Stuck" else ""'), ['Turn.stuck']);
  assert.deepEqual(readBy('extension Turn { var words: String { stuck ? "Stuck" : "" } }'), ['Turn.stuck']);
  assert.deepEqual(readBy('fun Turn.more() = copy(stuck = true)'), []);
});

test("another record's field of the same name is told apart", () => {
  // The case it was made for: Android shows a worker's reason, never a stop's.
  assert.deepEqual(readBy('fun Card(worker: Worker) { Text(worker.reason) }', 'fun Row(stop: Stop) { Retry(stop.after) }'), ['Stop.after', 'Worker.reason']);
  // Also when both are in one file and the types are written down.
  assert.deepEqual(readBy('fun Card(worker: Worker, stop: Stop) { Text(worker.reason); Retry(stop.after) }'), ['Stop.after', 'Worker.reason']);
  assert.deepEqual(readBy('fun Row(stop: Stop) { Text(stop.reason) }'), ['Stop.reason']);
});

test('what it cannot tell apart counts as read, but not as shown to the other app', () => {
  assert.deepEqual(readBy('fun Row(live: Live) = live.stop?.let { Text(it.reason) }'), ['Live.stop', 'Stop.reason']);
  assert.ok(readBy('val stop = live.stop\nText(stop.reason)').includes('Stop.reason'));
  // Held by the app under a name of its own.
  assert.ok(readBy('class Row(val held: Stop)', 'Text(row.held.reason)').includes('Stop.reason'));
  assert.ok(readBy('var held by mutableStateOf<Stop?>(null)', 'Text(row.held?.reason)').includes('Stop.reason'));
  const guess = 'fun Card(worker: Worker, stop: Stop) { list.map { it.reason } }';
  assert.deepEqual([readBy(guess), surelyBy(guess)], [['Stop.reason', 'Worker.reason'], []]);
  const by = (mac, android) => gaps({ mac: reads([mac], state), android: reads([android], state) });
  assert.deepEqual(by(guess, ''), { mac: [], android: [] });
  assert.deepEqual(by('fun Row(stop: Stop) { Text(stop.reason) }', guess), { mac: [], android: [] });
  assert.deepEqual(by('fun Row(stop: Stop) { Text(stop.reason) }', ''), { mac: [], android: ['Stop.reason'] });
});

const fields = state.fields;
const all = (...names) => ({ may: new Set(names), sure: new Set(names) });
const read = { mac: all('Turn.stuck', 'Turn.calls', 'Stop.reason', 'Stop.after'), android: all('Turn.calls') };
const check = (baseline, by = read) => compare(gaps(by), by, fields, baseline);

test('a gap without an entry fails and names the field and what to do', () => {
  const { problems } = check({ android: { 'Turn.stuck': '#12', 'Stop.after': '#12' } });
  assert.equal(problems.length, 1);
  assert.match(problems[0], /Android never reads Stop\.reason.*the reason it doesn.t apply there/);
});

test('an entry needs a reason; the old ones have an issue', () => {
  assert.deepEqual(check({ android: { 'Turn.stuck': '#12', Stop: 'The phone never stops a turn' } }).problems, []);
  assert.match(check({ android: { 'Turn.stuck': 'later', Stop: '#12' } }).problems[0], /"Turn\.stuck" under "android" needs a reason/);
});

test('a whole record covers its fields only while the app reads none of them', () => {
  const { problems } = check({ android: { Turn: '#12', Stop: '#12' } });
  assert.ok(problems.some((p) => /never reads Turn\.stuck/.test(p)));
});

test('an entry goes away with its gap', () => {
  const both = { ...read, android: read.mac };
  const { problems, settled } = check({ android: { 'Turn.stuck': '#12' }, web: {} }, both);
  assert.match(problems[1], /unknown app "web"/);
  assert.match(problems[0], /"Turn\.stuck" is no longer a gap of Android.*--update/);
  assert.deepEqual(settled, [['android', 'Turn.stuck']]);
});

test('an entry stays while a read is only a guess', () => {
  const guess = 'fun Card(worker: Worker, stop: Stop) { list.map { it.reason } }';
  const shows = 'fun Row(stop: Stop) { Text(stop.reason) }';
  const settles = (mac, android, key = 'Stop.reason') => check({ android: { [key]: '#534' } }, { mac: reads([mac], state), android: reads([android], state) }).settled.length;
  assert.equal(settles(shows, ''), 0);
  assert.equal(settles(shows, guess), 0);
  assert.equal(settles(shows, guess, 'Stop'), 0);
  assert.equal(settles(guess, ''), 0);
  assert.equal(settles(shows, shows), 1);
  assert.equal(settles(shows, shows, 'Stop'), 1);
  assert.equal(settles('', ''), 1);
  assert.equal(settles(shows, '', 'Stop.gone'), 1);
});

test('the script fails on a new gap, and when it finds nothing to compare', () => {
  const root = mkdtempSync(join(tmpdir(), 'core-state-'));
  const write = (path, text) => {
    mkdirSync(dirname(join(root, path)), { recursive: true });
    writeFileSync(join(root, path), text);
  };
  try {
    write('design/scripts/x', '');
    cpSync(new URL('../scripts/core-state.mjs', import.meta.url), join(root, 'design/scripts/core-state.mjs'));
    const names = Array.from({ length: 120 }, (_, i) => `field${i}`);
    write(paths.records, `data class Big (\n${names.map((n) => `    var \`${n}\`: kotlin.String`).join('\n    ,\n')}\n)\n`);
    write(paths.functions, '');
    write(paths.baseline, '{}');
    write(`${apps.mac.sources}/All.swift`, `let big: Big\n${names.map((n) => `big.${n}`).join('\n')}`);
    const android = (list) => write(`${apps.android.sources}/All.kt`, `val big: Big\n${list.map((n) => `big.${n}`).join('\n')}`);
    const run = (...args) => spawnSync(process.execPath, [join(root, 'design/scripts/core-state.mjs'), ...args], { encoding: 'utf8' });
    android(names);
    assert.equal(run().status, 0);
    android(names.slice(1));
    const failed = run();
    assert.equal(failed.status, 1);
    assert.match(failed.stderr, /Android never reads Big\.field0/);
    write(paths.baseline, '{"android": {"Big.field0": "#12"}}');
    assert.equal(run().status, 0);
    android(names);
    assert.equal(run().status, 1);
    assert.equal(run('--update').status, 0);
    assert.equal(run().status, 0);
    android([]);
    assert.match(run().stderr, /only 0 fields read by android found/);
  } finally {
    rmSync(root, { recursive: true });
  }
});
