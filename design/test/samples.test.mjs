// design/samples.json names what the apps draw for the side-by-side page.
// That each app draws every state is checked by the apps' own tests
// (SharedSamplesTests.swift, SharedSamplesTest.kt).
import assert from 'node:assert/strict';
import { existsSync, readFileSync, readdirSync } from 'node:fs';
import { test } from 'node:test';

const file = (path) => new URL(`../${path}`, import.meta.url);
const samples = JSON.parse(readFileSync(file('samples.json'), 'utf8'));
const catalog = readdirSync(file('catalog')).filter((name) => name.endsWith('.js')).map((name) => readFileSync(file(`catalog/${name}`), 'utf8')).join('\n');

test('every section has states, a spec and its place in the catalog', () => {
  assert.ok(Object.keys(samples).length > 0);
  for (const [id, section] of Object.entries(samples)) {
    assert.match(id, /^[a-z-]+$/);
    assert.ok(section.title && Object.keys(section.states).length > 0, id);
    for (const [state, title] of Object.entries(section.states)) assert.ok(/^[a-z-]+$/.test(state) && title, `${id}: ${state}`);
    assert.ok(existsSync(file(`components/${section.spec}`)), `${id}: ${section.spec}`);
    assert.ok(section.catalog.length > 0, id);
    for (const part of section.catalog) assert.ok(catalog.includes(`section('${part}'`), `${id}: the catalog has no section "${part}"`);
  }
});
