#!/usr/bin/env node
// Local server for the design catalog (make catalog).
//
// Serves design/ on 127.0.0.1 only. The catalog's token controls POST their
// edits to /api/tokens; the server writes them into design/tokens/*.json and
// regenerates design/generated/**, so the tokens file stays the one source.
// --read-only serves the page without the save endpoint (screenshots, CI).
import { createServer } from 'node:http';
import { readFile, writeFile, mkdir } from 'node:fs/promises';
import { dirname, extname, join, normalize, sep } from 'node:path';
import { fileURLToPath } from 'node:url';
import { generate } from './build.mjs';
import { parseColor } from './contrast.mjs';

const root = join(dirname(fileURLToPath(import.meta.url)), '..');
const args = process.argv.slice(2);
const readOnly = args.includes('--read-only');
const port = Number(args[args.indexOf('--port') + 1]) || Number(process.env.PORT) || 4600;
const host = '127.0.0.1';
const types = { '.html': 'text/html', '.css': 'text/css', '.js': 'text/javascript', '.mjs': 'text/javascript', '.json': 'application/json', '.svg': 'image/svg+xml', '.png': 'image/png' };

async function writeGenerated() {
  const { files } = await generate();
  for (const [path, content] of Object.entries(files)) {
    await mkdir(dirname(join(root, path)), { recursive: true });
    await writeFile(join(root, path), content);
  }
}

// Each edit: { key: "color.surface.content", mode: "light" | "dark", value }.
// Colors in color.* go to color.<mode>.tokens.json; everything else to the
// shared file the token lives in (mode is ignored there).
function validValue(type, value) {
  const isNum = (n) => typeof n === 'number' && Number.isFinite(n);
  const isColor = (c) => { try { parseColor(c); return true; } catch { return false; } };
  switch (type) {
    case 'color': return typeof value === 'string' && (isColor(value) || /^\{[\w.]+\}$/.test(value));
    case 'gradient': return Array.isArray(value) && value.length >= 2 && value.every((s) => s && isNum(s.position) && s.position >= 0 && s.position <= 1 && typeof s.color === 'string' && (isColor(s.color) || /^\{[\w.]+\}$/.test(s.color)));
    case 'dimension': return typeof value === 'string' && /^\d+(\.\d+)?px$/.test(value) && parseFloat(value) <= 2000;
    case 'duration': return typeof value === 'string' && /^\d+(\.\d+)?ms$/.test(value) && parseFloat(value) <= 60000;
    case 'number': return isNum(value) && Math.abs(value) <= 10000;
    default: return false;
  }
}

async function applyEdits(edits) {
  const { tokens } = await generate();
  const byKey = new Map(tokens.map((t) => [t.key, t]));
  const files = new Map();
  for (const edit of edits) {
    const token = byKey.get(edit?.key);
    if (!token) throw new Error(`unknown token ${edit?.key}`);
    if (!validValue(token.type, edit.value)) throw new Error(`invalid value for ${token.key} (${token.type})`);
    const file = token.modal ? `tokens/color.${edit.mode === 'dark' ? 'dark' : 'light'}.tokens.json` : token.file;
    if (!files.has(file)) files.set(file, JSON.parse(await readFile(join(root, file), 'utf8')));
    let node = files.get(file);
    for (const part of token.path) node = node?.[part];
    if (!node || !('$value' in node)) throw new Error(`${token.key} not found in ${file}`);
    node.$value = edit.value;
  }
  for (const [file, json] of files) await writeFile(join(root, file), JSON.stringify(json, null, 2) + '\n');
  await writeGenerated();
  return [...files.keys()];
}

const server = createServer(async (req, res) => {
  const url = new URL(req.url, `http://${host}:${port}`);
  const send = (status, body, type = 'application/json') => { res.writeHead(status, { 'content-type': type, 'cache-control': 'no-store' }); res.end(body); };
  try {
    if (url.pathname === '/api/status') return send(200, JSON.stringify({ writable: !readOnly }));
    if (url.pathname === '/api/tokens' && req.method === 'POST') {
      if (readOnly) return send(403, JSON.stringify({ error: 'read-only' }));
      // Only the catalog page itself may save (no cross-site requests).
      const origin = req.headers.origin;
      if (origin && origin !== `http://${host}:${port}` && origin !== `http://localhost:${port}`) return send(403, JSON.stringify({ error: 'origin' }));
      if (req.headers['content-type'] !== 'application/json') return send(415, JSON.stringify({ error: 'json only' }));
      let body = '';
      for await (const chunk of req) { body += chunk; if (body.length > 1e6) throw new Error('too large'); }
      const files = await applyEdits(JSON.parse(body).edits ?? []);
      return send(200, JSON.stringify({ saved: files }));
    }
    if (url.pathname === '/') { res.writeHead(302, { location: '/catalog/' }); return res.end(); }
    let path = normalize(decodeURIComponent(url.pathname));
    if (path.endsWith(sep)) path += 'index.html';
    const full = join(root, path);
    if (!full.startsWith(root + sep) || full.includes(`${sep}node_modules${sep}`)) return send(404, 'not found', 'text/plain');
    return send(200, await readFile(full), types[extname(full)] ?? 'application/octet-stream');
  } catch (error) {
    return send(error.code === 'ENOENT' ? 404 : 400, JSON.stringify({ error: String(error.message ?? error) }));
  }
});

server.listen(port, host, () => console.log(`Design catalog: http://${host}:${port}/catalog/${readOnly ? ' (read-only)' : ''}`));
