// WCAG contrast checks over the resolved tokens, in both appearances.
// Translucent colors are composited over what is beneath them in the app, so
// a pair is checked the way it is seen (for example the composer glass over
// the transcript, or a needs-you row over the sidebar over each backdrop).

export function parseColor(str) {
  const s = String(str).trim();
  let m = s.match(/^#([0-9a-f]{6})([0-9a-f]{2})?$/i);
  if (m) {
    const n = parseInt(m[1], 16);
    return [(n >> 16) & 255, (n >> 8) & 255, n & 255, m[2] ? parseInt(m[2], 16) / 255 : 1];
  }
  m = s.match(/^rgba?\(\s*([\d.]+)\s*,\s*([\d.]+)\s*,\s*([\d.]+)\s*(?:,\s*([\d.]+)\s*)?\)$/i);
  if (m) return [+m[1], +m[2], +m[3], m[4] === undefined ? 1 : +m[4]];
  throw new Error(`unsupported color ${str}`);
}

// Composite a list of colors, bottom first, into one opaque color.
export function over(...layers) {
  let [r, g, b] = [0, 0, 0];
  for (const layer of layers) {
    const [lr, lg, lb, a] = typeof layer === 'string' ? parseColor(layer) : layer;
    r = lr * a + r * (1 - a); g = lg * a + g * (1 - a); b = lb * a + b * (1 - a);
  }
  return [r, g, b, 1];
}

const withAlpha = (c, a) => { const [r, g, b, ca] = parseColor(c); return [r, g, b, ca * a]; };

function luminance([r, g, b]) {
  const f = (v) => { v /= 255; return v <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4; };
  return 0.2126 * f(r) + 0.7152 * f(g) + 0.0722 * f(b);
}

export function ratio(a, b) {
  const [x, y] = [luminance(a), luminance(b)].sort((p, q) => q - p);
  return (x + 0.05) / (y + 0.05);
}

// Pairs: [label, foreground(get), background layers(get), minimum].
// TEXT = 4.5 (body text), ICON = 3 (icons, badges, large text).
const TEXT = 4.5;
const ICON = 3;
const BLURRED_TEXT_COVER = 0.35;

function pairs(get, mode) {
  const content = get('color.surface.content');
  const backdrops = ['dusk', 'ember', 'sea', 'moss', 'graphite'];
  const backdropOpacity = get('color.backdropOpacity');
  // The sidebar is the sidebar tint over the backdrop stop over the desktop;
  // the desktop is unknown, so assume the content color beneath.
  const bare = backdrops.flatMap((b) => get(`backdrop.${b}`).map((s, i) => [
    `sidebar over ${b} backdrop stop ${i}`,
    [content, withAlpha(s.color, backdropOpacity), get('color.surface.sidebarTint')],
  ]));
  // Its chats lie in their project's box.
  const boxes = bare.map(([label, layers]) => [label.replace('sidebar', 'project box'), [...layers, get('color.surface.sidebarBox')]]);
  const sidebars = [...bare, ...boxes];
  const list = [];
  for (const fg of ['primary', 'secondary']) {
    for (const bg of ['content', 'card', 'userBubble', 'code']) {
      list.push([`text.${fg} on surface.${bg}`, get(`color.text.${fg}`), [content, get(`color.surface.${bg}`)], TEXT]);
    }
    for (const [label, layers] of sidebars) list.push([`text.${fg} on ${label}`, get(`color.text.${fg}`), layers, TEXT]);
    for (const [label, layers] of sidebars) list.push([`text.${fg} on selected row, ${label}`, get(`color.text.${fg}`), [...layers, get('color.surface.selection')], TEXT]);
    // Glass over the transcript. The glass blurs what is beneath it, so text
    // under it reaches the glass as an average: assume a dense block where
    // text covers BLURRED_TEXT_COVER of the area (well above normal prose).
    const blurredText = withAlpha(get('color.text.primary'), BLURRED_TEXT_COVER);
    for (const [name, beneath] of [['content', []], ['blurred text', [blurredText]]]) {
      list.push([`text.${fg} on surface.glass over ${name}`, get(`color.text.${fg}`), [content, ...beneath, get('color.surface.glass')], TEXT]);
    }
  }
  for (const [label, layers] of sidebars) {
    for (const end of ['needsYouRow', 'needsYouRowEnd']) {
      list.push([`text.onNeedsYou on state.${end}, ${label}`, get('color.text.onNeedsYou'), [...layers, get(`color.state.${end}`)], TEXT]);
    }
  }
  // A card that needs you: tint over the card, plus the breathing layer at
  // its peak (the same tint again at 0.9).
  for (const end of ['needsYouCard', 'needsYouCardEnd', 'riskCard', 'riskCardEnd']) {
    const tint = get(`color.state.${end}`);
    const layers = [content, get('color.surface.card'), tint, withAlpha(tint, 0.9)];
    for (const fg of ['primary', 'secondary']) list.push([`text.${fg} on card with state.${end}`, get(`color.text.${fg}`), layers, TEXT]);
    list.push([`text.primary on fill.secondary on card with state.${end}`, get('color.text.primary'), [...layers, get('color.fill.secondary')], TEXT]);
    for (const fg of ['primary', 'secondary']) {
      const well = [...layers, get('color.surface.cardWell')];
      list.push([`text.${fg} on surface.cardWell on card with state.${end}`, get(`color.text.${fg}`), well, TEXT]);
      list.push([`text.${fg} on the picked option, state.${end}`, get(`color.text.${fg}`), [...layers, get('color.surface.selection')], TEXT]);
    }
    list.push([`risk.text on risk.fill on card with state.${end}`, get('color.risk.text'), [...layers, get('color.risk.fill')], TEXT]);
  }
  // The working pill: the running gradient at workingWash over the content,
  // checked at every stop of the loop.
  for (const [i, stop] of get('gradient.runningLoop').entries()) {
    for (const fg of ['primary', 'secondary']) list.push([`text.${fg} on working pill, stop ${i}`, get(`color.text.${fg}`), [content, withAlpha(stop.color, get('color.workingWash'))], TEXT]);
  }
  // The finished activity panel: glass with the finished tint, over blurred text.
  for (const fg of ['primary', 'secondary']) list.push([`text.${fg} on finished activity panel`, get(`color.text.${fg}`), [content, withAlpha(get('color.text.primary'), BLURRED_TEXT_COVER), get('color.surface.glass'), get('color.state.finishedTint')], TEXT]);
  // The box below an answer: a card with its tint, the agent's words with links, and the risk color.
  for (const [name, tint] of [['green', 'state.finishedTint'], ['amber', 'state.needsYouCard'], ['neutral', 'surface.cardWell']]) {
    const layers = [content, get('color.surface.card'), get(`color.${tint}`)];
    for (const fg of ['text.primary', 'text.secondary', 'text.link', 'risk.text']) list.push([`${fg} on the ${name} box`, get(`color.${fg}`), layers, TEXT]);
  }
  // The finished pill: the finished gradient at workingWash.
  for (const [i, stop] of get('gradient.finished').entries()) {
    for (const fg of ['primary', 'secondary']) list.push([`text.${fg} on finished pill, stop ${i}`, get(`color.text.${fg}`), [content, withAlpha(stop.color, get('color.workingWash'))], TEXT]);
  }
  // Counts on the needs-you gradient (the Aitvaras button's badge) use ink in
  // both appearances: amber is bright in both.
  for (const [i, stop] of get('gradient.needsYou').entries()) list.push([`neutral ink on needsYou stop ${i}`, get('palette.neutral.ink'), [content, stop.color], TEXT]);
  for (const [i, stop] of get('gradient.risk').entries()) list.push([`neutral ink on risk stop ${i}`, get('palette.neutral.ink'), [content, stop.color], TEXT]);
  list.push(['text.link on surface.content', get('color.text.link'), [content], TEXT]);
  const terminal = [get('color.surface.terminal')];
  list.push(['text.terminal on surface.terminal', get('color.text.terminal'), terminal, TEXT]);
  // Its state words ("running") are at 70%.
  list.push(['text.terminal at 70% on surface.terminal', withAlpha(get('color.text.terminal'), 0.7), terminal, TEXT]);
  list.push(['text.terminalCommand on surface.terminal', get('color.text.terminalCommand'), terminal, TEXT]);
  list.push(['prompt on surface.terminal', get('palette.dusk.light'), terminal, TEXT]);
  list.push(['green on surface.terminal', get('palette.green.light'), terminal, TEXT]);
  // Black is a ground in most programs; as text it stays readable, no more.
  for (const name of ['black', 'red', 'green', 'yellow', 'blue', 'magenta', 'cyan', 'white'].flatMap((n) => [n, `bright${n[0].toUpperCase()}${n.slice(1)}`]).filter((n) => n !== 'black')) {
    list.push([`terminal.${name} on surface.terminal`, get(`color.terminal.${name}`), terminal, TEXT]);
  }
  list.push(['text.terminalFailed on surface.terminal', get('color.text.terminalFailed'), terminal, TEXT]);
  for (const [i, s] of get('color.accent.primary').entries()) {
    list.push([`text.onAccent on accent.primary stop ${i}`, get('color.text.onAccent'), [content, s.color], TEXT]);
  }
  // The dragon on the phone's round button: white that thins out to 60% along
  // the button's own gradient. The round mark covers 15% to 85% of its
  // gradient and the middle 40% of the button's.
  const mix = (a, b, t) => { const [x, y] = [parseColor(a), parseColor(b)]; return `rgba(${x.map((v, i) => v + (y[i] - v) * t).join(',')})`; };
  const fill = get('color.accent.primary').map((s) => s.color);
  for (const [name, t] of [['start', 0], ['middle', 0.5], ['end', 1]]) {
    list.push([`dragon on accent.primary, ${name}`, withAlpha(get('color.text.onAccent'), 1 - 0.4 * (0.15 + 0.7 * t)), [content, mix(fill[0], fill.at(-1), 0.3 + 0.4 * t)], ICON]);
  }
  for (const state of ['running', 'needsYou', 'finished', 'failed', 'stopped']) {
    list.push([`state.${state} on surface.content`, get(`color.state.${state}`), [content], ICON]);
  }
  const glass = [content, withAlpha(get('color.text.primary'), BLURRED_TEXT_COVER), get('color.surface.glass')];
  list.push(['risk.text on risk.fill on glass', get('color.risk.text'), [...glass, get('color.risk.fill')], TEXT]);
  list.push(['risk.text on risk.fill on glass over content', get('color.risk.text'), [content, get('color.surface.glass'), get('color.risk.fill')], TEXT]);
  list.push(['line.focus on surface.content', get('color.line.focus'), [content], ICON]);
  list.push(['accent.destructive on surface.content', get('color.accent.destructive'), [content], TEXT]);
  list.push(['accent.destructive on surface.card', get('color.accent.destructive'), [content, get('color.surface.card')], TEXT]);
  list.push(['accent.destructive on surface.cardWell on surface.glass', get('color.accent.destructive'), [content, get('color.surface.glass'), get('color.surface.cardWell')], TEXT]);
  list.push(['text.onAccent on accent.destructiveFill', get('color.text.onAccent'), [get('color.accent.destructiveFill')], TEXT]);
  for (const fg of ['primary', 'secondary']) list.push([`text.${fg} on surface.cardWell on card`, get(`color.text.${fg}`), [content, get('color.surface.card'), get('color.surface.cardWell')], TEXT]);
  // Warnings sit on plain content (the chat header) and on cards, which can
  // also be waiting for you.
  for (const [name, layers] of [['content', []], ['card', [get('color.surface.card')]], ['waiting card', [get('color.surface.card'), get('color.state.needsYouCard')]]]) {
    list.push([`risk.text on risk.fill on ${name}`, get('color.risk.text'), [content, ...layers, get('color.risk.fill')], TEXT]);
  }
  for (const fg of ['primary', 'secondary']) {
    list.push([`text.${fg} on fill.secondary on content`, get(`color.text.${fg}`), [content, get('color.fill.secondary')], TEXT]);
    list.push([`text.${fg} on selected row, content`, get(`color.text.${fg}`), [content, get('color.surface.selection')], TEXT]);
    // Diff lines: added on the finished tint, removed on the risk fill.
    list.push([`text.${fg} on added line`, get(`color.text.${fg}`), [content, get('color.state.finishedTint')], TEXT]);
    list.push([`text.${fg} on removed line`, get(`color.text.${fg}`), [content, get('color.risk.fill')], TEXT]);
  }
  // The phone: glass groups and the bar over the backdrop, and the composer's
  // risk chip on that glass while a chat slides away.
  for (const [name, layers] of sidebars) {
    const glassOver = [...layers, get('color.surface.glass')];
    for (const fg of ['primary', 'secondary', 'link']) list.push([`text.${fg} on surface.glass over ${name}`, get(`color.text.${fg}`), glassOver, TEXT]);
    list.push([`text.primary on surface.selection on surface.glass over ${name}`, get('color.text.primary'), [...glassOver, get('color.surface.selection')], TEXT]);
    list.push([`risk.text on risk.fill on surface.glass over ${name}`, get('color.risk.text'), [...glassOver, get('color.risk.fill')], TEXT]);
    for (const fg of ['primary', 'secondary']) list.push([`text.${fg} on fill.secondary over ${name}`, get(`color.text.${fg}`), [...layers, get('color.fill.secondary')], fg === 'primary' ? TEXT : ICON]);
    // Red and link text isn't strong enough on the bare backdrop: always on glass.
    list.push([`accent.destructive on surface.glass over ${name}`, get('color.accent.destructive'), glassOver, TEXT]);
  }
  return list.map(([label, fg, bg, min]) => ({ label: `${label} (${mode})`, fg, bg, min }));
}

export function contrastReport(tokens) {
  const out = [];
  for (const mode of ['light', 'dark']) {
    const map = new Map(tokens.map((t) => [t.key, t[mode]]));
    const get = (k) => { if (!map.has(k)) throw new Error(`contrast pair uses unknown token ${k}`); return map.get(k); };
    for (const p of pairs(get, mode)) {
      const bg = over(...p.bg);
      const fg = over(bg, p.fg);
      out.push({ label: p.label, ratio: ratio(fg, bg), min: p.min });
    }
  }
  return out;
}

export function contrastFailures(tokens) {
  return contrastReport(tokens).filter((r) => r.ratio < r.min)
    .map((r) => `${r.label}: ${r.ratio.toFixed(2)} < ${r.min}`);
}
