// Design catalog: renders every component state in light and dark from the
// generated tokens, with live token controls that save back to design/tokens
// through scripts/catalog-server.mjs. Sample content is fictional.
import { icon, dotGlyph, addGlyphs } from './icons.js';
import { useTokens, animate, animateHeight } from './motion.js';
import { panelHtml, play, toggleHistory, toggleCompact } from './activity.js';
import { cssLinear, settle } from '../scripts/spring.mjs';
import { addSurfaces, surfaceClick, navGroups, referenceViews, allCards } from './surfaces.js';
import { card, command, suggested } from './cards.js';
import { addPhone, bindPhone, phoneGroups } from './phone.js';

const state = {
  // ?theme=light or dark shows one appearance.
  appearance: { light: 'light', dark: 'dark' }[new URLSearchParams(location.search).get('theme')] ?? 'both',
  platform: new URLSearchParams(location.search).get('platform') === 'android' ? 'android' : 'mac',
  tokens: [],
  byKey: new Map(),
  edits: new Map(), // key -> { light?, dark? } source values
  editMode: 'light',
  writable: false,
  chatSize: null, // runtime Cmd +/- size in px; not a token edit
  backdrop: 'dusk',
  aitvarasDemo: 'clean',
};

// ---------- helpers ----------

const h = (strings, ...values) => strings.reduce((out, s, i) => out + s + (i < values.length ? (Array.isArray(values[i]) ? values[i].join('') : values[i] ?? '') : ''), '');

function panes(render, { single = false } = {}) {
  const modes = state.appearance === 'both' ? ['light', 'dark'] : [state.appearance];
  return h`<div class="duo ${single || modes.length === 1 ? 'single' : ''}">${modes.map((m) => h`<div class="pane" data-theme="${m}"><div class="pane-label">${m}</div>${render(m)}</div>`)}</div>`;
}

// Chat glyphs carry the small dot (icon.badgeSm); device and service rows the
// regular one (icon.badge).
const glyph = (name, badge, size = 'sm') => h`<span class="glyph">${icon(name, { size: 15 })}${badge ? badgeHtml(badge, size) : ''}</span>`;
function badgeHtml(kind, size = '') {
  const c = `badge ${size}`;
  switch (kind) {
    case 'running': return `<span class="${c} running" aria-label="Running"></span>`;
    case 'needs': return `<span class="${c} needs" aria-label="Needs you"></span>`;
    case 'finished': return `<span class="${c} finished" aria-label="Finished, new"></span>`;
    // Dots that carry a glyph always use the regular size: a glyph needs room.
    case 'failed': return `<span class="badge failed" aria-label="Failed">${dotGlyph('exclamation')}</span>`;
    case 'stuck': return `<span class="badge stuck" aria-label="Not responding">${dotGlyph('ellipsis')}</span>`;
    case 'stopped': return `<span class="badge stopped" aria-label="Stopped">${dotGlyph('pause')}</span>`;
    default: return '';
  }
}

const chats = [
  { title: 'Fix flaky sync test', glyph: 'bug', state: 'running', meta: '' },
  { title: 'Draft release notes', glyph: 'doc', state: 'needs', meta: '' },
  { title: 'Plan the week', glyph: 'calendar', state: 'finished', meta: '' },
  { title: 'Branch cleanup', glyph: 'branch', state: 'seen', meta: '2d' },
  { title: 'Usage chart for the dashboard', glyph: 'chart', state: 'failed', meta: '' },
  { title: 'Migrate build script', glyph: 'terminal', state: 'stopped', meta: '' },
];

const chatRow = (c, { selected = false } = {}) => h`<div class="chat-row ${c.state === 'needs' ? 'needs-row' : ''} ${selected ? 'selected' : ''}" title="${c.title}">${glyph(c.glyph, c.state === 'seen' ? null : c.state)}<span class="title">${c.title}</span>${c.meta ? `<span class="meta">${c.meta}</span>` : ''}</div>`;

/** A project's heading: its icon, its name, how many chats run or wait. A folded one has its most urgent status at the icon. */
const projectHead = (name, symbol, { running = 0, waiting = 0, open = true, status = null, says = '' } = {}) => h`<div class="folder-head">${status ? `<span title="${says}">${glyph(symbol, status)}</span>` : glyph(symbol)}<span>${name}</span>${running + waiting ? `<span class="active-count ${waiting ? 'waits' : ''}" title="${[waiting && `${waiting} waiting`, running && `${running} running`].filter(Boolean).join(', ')}">${running + waiting}</span>` : ''}${icon(open ? 'chevronDown' : 'chevronRight', { size: 14, cls: 'chev agg' })}</div>`;

// ---------- sections ----------

const sections = [];
const section = (id, title, lead, body) => sections.push({ id, title, lead, body });

section('palette', 'Palette and gradients', 'Dusk is the accent for the primary action (Send, Approve, the primary button), focus, selection and links; other controls are neutral. Ember is brand and warmth only, never a control. State colors mean one thing each. Hover a swatch for its value.', () => panes((mode) => {
  const sw = (name, use, css, wide = false) => h`<div class="swatch"><div class="chip ${wide ? 'wide' : ''}" style="background:${css}" title="${css}"></div><div class="name">${name}</div><div class="use">${use}</div></div>`;
  return h`<div class="stack">
    <div class="grid-auto">
      ${sw('Dusk', 'Send, Approve, links, focus, selection', 'linear-gradient(100deg, var(--gradient-dusk))')}
      ${sw('Primary button', 'Two-stop Dusk, subtle', 'linear-gradient(100deg, var(--color-accent-primary))')}
      ${sw('Ember', 'Dragon, empty states, warm ends', 'linear-gradient(100deg, var(--gradient-ember))')}
      ${sw('Running', 'Flows through the dot, looping', 'linear-gradient(90deg in oklab, var(--gradient-running-loop))')}
      ${sw('Needs you', 'Row background, badge', 'linear-gradient(100deg, var(--gradient-needs-you))')}
      ${sw('Finished', 'Static dot, slight gradient', 'linear-gradient(135deg, var(--gradient-finished))')}
      ${sw('Gauge low', 'Usage and context pills', 'linear-gradient(90deg, var(--gradient-gauge-low))')}
      ${sw('Gauge elevated', '', 'linear-gradient(90deg, var(--gradient-gauge-elevated))')}
      ${sw('Gauge high', '', 'linear-gradient(90deg, var(--gradient-gauge-high))')}
    </div>
    <div class="grid-auto">
      ${sw('Content', 'Opaque transcript', 'var(--color-surface-content)')}
      ${sw('Card', 'Cards in the transcript', 'var(--color-surface-card)')}
      ${sw('User bubble', '', 'var(--color-surface-user-bubble)')}
      ${sw('Glass', 'Composer, popovers (fallback tint)', 'var(--color-surface-glass)')}
      ${sw('Text', 'Body, chat names, labels', 'var(--color-text-primary)')}
      ${sw('Secondary text', 'Metadata only', 'var(--color-text-secondary)')}
      ${sw('Link', '', 'var(--color-text-link)')}
      ${sw('Failed', '', 'var(--color-state-failed)')}
      ${sw('Risk', 'Full access and other risky grants', 'var(--color-risk-fill)')}
      ${sw('Stopped', '', 'var(--color-state-stopped)')}
    </div>
  </div>`;
}));

section('radii', 'Corner radii', 'Two radii plus capsules. Anything smaller is derived, never a new step: inline code uses half of sm, and nested shapes are concentric (the inner radius is the outer radius minus the padding between them).', () => panes(() => h`
  <div class="radius-demo">
    ${[['sm', '8 pt', 'buttons, fields, rows, square chips'], ['lg', '16 pt', 'cards, code blocks, composer, panels, popovers'], ['full', 'capsule', 'chips, gauges, Send, dots']].map(([k, v, u]) => h`
      <div class="swatch"><div class="shape" style="border-radius:var(--radius-${k})">${k}</div><div class="name">${v}</div><div class="use">${u}</div></div>`)}
  </div>
  <div style="margin-top:20px" class="row">
    <div class="concentric"><div class="inner"><button class="btn primary">Concentric</button></div></div>
    <span class="label">lg panel → padding → inner → button: each radius shrinks by the padding</span>
    <span class="label">Inline: <code style="font-family:var(--font-mono);background:var(--color-surface-code);padding:.1em .35em;border-radius:calc(var(--radius-sm) / 2)">sync.until(.merged)</code> uses sm ÷ 2</span>
  </div>`));

section('buttons', 'Buttons', 'Exactly four kinds. One primary per surface. Icon-only buttons are plain or secondary and always have a tooltip.', () => panes(() => {
  const states = [['', 'Normal'], ['is-hover', 'Hover'], ['is-pressed', 'Pressed'], ['is-focus', 'Focus'], ['is-disabled', 'Disabled']];
  const kinds = [['primary', 'Approve'], ['secondary', 'Revise'], ['plain', 'Details'], ['destructive', 'Delete']];
  return h`<div class="btn-table">
      <span></span>${states.map(([, l]) => `<span class="label">${l}</span>`)}
      ${kinds.map(([k, label]) => h`<span class="label">${k}</span>${states.map(([s]) => `<button class="btn ${k} ${s}" ${s === 'is-disabled' ? 'disabled' : ''}>${label}</button>`)}`)}
    </div>
    <div class="row" style="margin-top:18px">
      <button class="btn primary sm">Small</button><button class="btn primary">Regular</button><button class="btn primary lg">Large</button>
      <button class="btn secondary sm">Small</button><button class="btn secondary">Regular</button><button class="btn secondary lg">Large</button>
    </div>
    <div class="row" style="margin-top:14px">
      <button class="btn primary send" title="Send">${icon('arrowUp', { size: 20, stroke: 2.25 })}</button>
      <button class="btn secondary send" title="Stop">${icon('stop', { size: 16 })}</button>
      <button class="btn plain icon-only" title="Attach files">${icon('paperclip')}</button>
      <button class="btn secondary icon-only" title="New chat">${icon('compose')}</button>
      <button class="btn destructive confirm">Delete chat</button>
      <span class="label">Send, Stop, icon-only, destructive confirmation</span>
    </div>`;
}));

section('states', 'Chat states', 'Motion only while something happens, and every animation loops without a seam. Running: colors flow through the dot in a seamless loop. Needs you: three strong flashes when it starts, then a slow drift and breathing until you open it. Titles stay full contrast in every state. Chat dots are the small size; device rows keep the regular size.', () => h`
  <div class="row" style="margin-bottom:10px"><button class="btn secondary sm" id="replay">Replay needs-you entry</button><span class="label">Use the top bar to simulate Reduce Motion and the opt-in setting.</span></div>
  ${panes(() => h`<div class="window" style="height:auto;grid-template-columns:1fr;box-shadow:none"><div class="backdrop"></div><div class="sidebar-area" style="width:auto"><div class="sidebar" style="padding:8px">
    ${chats.map((c) => h`<div class="row" style="gap:10px;flex-wrap:nowrap"><div style="flex:1;min-width:0">${chatRow(c)}</div><span class="label" style="width:84px">${{ running: 'Running', needs: 'Needs you', finished: 'Finished, new', seen: 'Seen', failed: 'Failed', stopped: 'Stopped' }[c.state]}</span></div>`)}
    ${chatRow({ ...chats[3], title: 'Selected row' }, { selected: true })}
    <div class="row" style="gap:10px;flex-wrap:nowrap;margin-top:6px"><div style="flex:1;min-width:0"><div class="chat-row needs-row entry-loop">${glyph('doc', 'needs')}<span class="title">Entry flashes, on repeat</span></div></div><span class="label" style="width:84px">First seconds</span></div>
  </div></div></div>`)}`);

// ---------- chat glyphs ----------
const glyphIcon = (name, size = 15) => icon(`glyph:${name}`, { size });

// Picker search: every typed word must start a word of the glyph's name, use
// or category; a word of 4+ letters may drop its last letter ("hike" finds
// "hiking"), and camelCase names count as separate words ("request").
function glyphMatches(text, tokens) {
  const words = text.replace(/([a-z])([A-Z])/g, '$1 $2').toLowerCase().split(/[^a-z0-9]+/).filter(Boolean);
  return tokens.every((t) => words.some((w) => w.startsWith(t) || (t.length >= 4 && w.startsWith(t.slice(0, -1)))));
}

section('glyphs', 'Chat glyphs', 'The fixed set of 62 outlined, monochrome glyphs (design/glyphs.json) for chats, services and MCP servers. The Mac draws the SF Symbol, Android and the web the Material Symbol; the catalog shows the Lucide stand-in. The agent picks one after the first exchange; it never changes on its own afterwards, only when you pick another or ask the agent. The chat bubble is the fallback. Below the grid: the picker, with search.', () => h`
  ${panes(() => h`<div class="glyph-grid">${glyphSet.categories.map((c) => h`
    <div class="glyph-cat"><div class="label">${c.title}</div><div class="glyph-cells">${glyphSet.glyphs.filter((g) => g.category === c.id).map((g) => `<div class="glyph-cell" title="${g.use}, SF: ${g.sf}, Material: ${g.material}"><span class="gl">${glyphIcon(g.name, 15)}</span><span class="gname">${g.name}</span></div>`)}</div></div>`)}</div>`)}
  <div class="label" style="margin:14px 0 6px">Picker (press a glyph; type to filter). The sample row shows the choice.</div>
  ${panes(() => h`<div class="row" style="align-items:flex-start;gap:24px">
    <div class="glyph-picker glass"><input class="gp-search" type="search" placeholder="Search glyphs" aria-label="Search glyphs">
      <div class="gp-list">${glyphSet.categories.map((c) => h`<div class="gp-cat" data-cat="${c.id}"><div class="label">${c.title}</div><div class="gp-cells">${glyphSet.glyphs.filter((g) => g.category === c.id).map((g) => `<button class="gp-cell ${g.name === 'hiking' ? 'on' : ''}" data-glyph="${g.name}" data-search="${g.name} ${g.use} ${c.title}" title="${g.use}">${glyphIcon(g.name, 16)}</button>`)}</div></div>`)}</div></div>
    <div class="gp-sample"><div class="chat-row selected"><span class="glyph gp-sample-glyph">${glyphIcon('hiking')}</span><span class="title">Weekend hike</span></div><div class="label gp-sample-name">hiking: Hiking and the outdoors</div></div>
  </div>`)}`);

// The working pill: the running gradient flows behind it, and the timer
// counts the time the agent has been working on this turn (it pauses while
// the turn waits for you).
const workingPill = (doing, seconds) => `<div class="working" data-start="${seconds}"><span class="spin-dot"></span><span class="w-label">Working</span><span class="w-doing">${doing}</span><span class="w-timer">0:${String(seconds).padStart(2, '0')}</span></div>`;

const transcriptBody = ({ working = true } = {}) => h`
  <div class="user-msg"><div>Can you find out why the sync test fails on CI only?</div></div>
  <p>The test waits for a fixed 200 ms before checking the merged log. On the CI runners the merge sometimes takes longer, so the assertion runs too early.</p>
  <h3>What I changed</h3>
  <ul><li>The test now waits for the <code>merged</code> event instead of sleeping.</li><li>A 5 s timeout fails the test with a clear message if the event never comes.</li></ul>
  <pre>await sync.until(.merged, timeout: .seconds(5))
#expect(log.entries.count == 3)</pre>
  <table><tr><th>Run</th><th>Before</th><th>After</th></tr><tr><td>Local</td><td>passed</td><td>passed</td></tr><tr><td>CI, 20 runs</td><td>3 failed</td><td>all passed</td></tr></table>
  <p>Nothing is committed yet. See the <a href="#">test file</a> for the full change.</p>
  ${working ? workingPill('Running the sync test 20 times', 38) : ''}`;

const gauge = (pct) => (pct >= 85 ? 'g-high' : pct >= 50 ? 'g-elevated' : 'g-low');
const usage = (five, week, own) => h`<span class="usage" title="Usage: 5-hour window ${five}%, weekly ${week}%${own ? `, ${own[0]} ${own[1]}%` : ''}"><span class="seg ${gauge(five)}"><span class="k">5h</span><span class="v">${five}%</span></span><span class="seg ${gauge(week)}"><span class="k">W</span><span class="v">${week}%</span></span>${own ? `<span class="seg ${gauge(own[1])}"><span class="k">${own[0]}</span><span class="v">${own[1]}%</span></span>` : ''}</span>`;
const usageMini = (five, week, ctx) => h`<span class="usage-mini" title="5h ${five}%, W ${week}%, context ${ctx}%"><span class="${gauge(five)}"></span><span class="${gauge(week)}"></span><span class="ctx" style="--fill:${ctx}%"></span></span>`;
const contextPill = (ctx) => h`<span class="context-pill" style="--fill:${ctx}%" title="Context ${ctx}% used">${icon('lines', { size: 14 })}</span>`;

// The four chips read like "This Mac, Opus, Auto, Plan"; one with a single
// possible choice is hidden (How, until Plan exists).
const modeChip = (mode) => ({
  ask: `<span class="chip" title="Ask: asks before every change">${icon('shield', { size: 13, cls: 'dim' })}Ask${icon('chevronsUpDown', { size: 12, cls: 'dim' })}</span>`,
  auto: `<span class="chip" title="Auto: works on its own in the project, asks when it's risky">${icon('sparkle', { size: 13, cls: 'dim' })}Auto${icon('chevronsUpDown', { size: 12, cls: 'dim' })}</span>`,
  open: `<span class="chip risk" title="Full access until you turn it off: runs anything without asking, outside the sandbox.">${icon('shieldAlert', { size: 13 })}Full access <span class="num">∞</span>${icon('chevronsUpDown', { size: 12 })}</span>`,
  full: `<span class="chip risk" title="Full access: runs anything without asking, outside the sandbox. Ends in 42 minutes.">${icon('shieldAlert', { size: 13 })}Full access <span class="num">42m</span>${icon('chevronsUpDown', { size: 12 })}</span>`,
})[mode];
// Dictation: what stands in the editor's place (composer.md, "Dictation").
const soundWave = (bars) => `<span class="sound-wave" aria-hidden="true">${Array.from({ length: bars }, (_, i) => {
  const level = i < bars * 0.3 ? 0 : Math.abs(Math.sin(i * 0.9) * Math.sin(i * 0.23 + 1));
  return `<i style="height:${Math.max(2, Math.round(level * 28))}px"></i>`;
}).join('')}</span>`;
const dictationStrip = (voice) => `<div class="editor dictation"><button class="btn plain icon-only sm" title="Discard recording">${icon('x', { size: 14 })}</button>${voice === 'recording' ? `${soundWave(140)}<span class="num dim">0:12</span>` : '<span class="placeholder">Transcribing…</span>'}</div>`;
const dictationLine = (text, ...buttons) => `<div class="dictation-line">${text}${buttons.map((b) => `<button>${b}</button>`).join('')}</div>`;
const composer = ({ text = '', focused = false, running = false, narrow = false, mode = 'auto', device = 'This Mac', deviceIcon = 'laptop', model = 'Opus', how = false, worktree = null, local = false, account = '', own = null, five = 64, week = 13, placeholder = 'Message', strip = '', files = '', chips = true, voice = '' } = {}) => h`
  <div class="composer glass ${focused ? 'focused' : ''}" ${narrow ? 'style="max-width:420px;margin:0"' : ''}>
    <div class="grip"></div>
    ${strip}${files}${voice ? dictationStrip(voice) : `<div class="editor">${text || `<span class="placeholder">${placeholder}</span>`}</div>`}
    <div class="controls-row">
      <button class="btn plain icon-only" title="Attach files">${icon('paperclip', { size: 15 })}</button>
      ${chips ? h`${device ? `<span class="chip" title="Runs on ${device}">${icon(deviceIcon, { size: 13, cls: 'dim' })}${device === 'This Mac' ? '' : `<span class="t chip-name">${device}</span>`}${icon('chevronsUpDown', { size: 12, cls: 'dim' })}</span>` : ''}
      <span class="chip" title="${local ? 'Local, Qwen 3' : `Claude Code${account ? ` (${account})` : ''}, ${model}, medium effort`}"><span class="agent-mark">${icon(local ? 'chip' : 'cloud', { stroke: 2.25 })}</span><span class="t chip-name">${local ? 'Qwen 3' : model}</span>${account ? `<span class="chip-account">· ${account}</span>` : ''}${local ? '' : '<span class="chip-effort"> Medium</span>'}${icon('chevronsUpDown', { size: 12, cls: 'dim' })}</span>
      ${modeChip(mode)}
      ${how ? `<span class="chip" title="Plan: the agent plans first and changes nothing">${icon('plan', { size: 13, cls: 'dim' })}Plan${icon('chevronsUpDown', { size: 12, cls: 'dim' })}</span>` : ''}
      ${worktree !== null ? `<span class="chip toggle-chip ${worktree ? 'on' : ''}" title="Work in a worktree: another chat is running in this checkout">${icon('branch', { size: 13, cls: 'dim' })}Own worktree</span>` : ''}` : ''}
      <span class="grow"></span>
      ${contextPill(35)}${local ? '<span class="chip num" title="42 tokens per second">42 tok/s</span>' : usage(five, week, own) + usageMini(five, week, 35)}
      ${running && !text && !files && voice !== 'recording' ? '<span class="send-room"></span>' : ''}<button class="btn ${voice === 'recording' ? 'secondary' : 'plain'} icon-only" title="${voice === 'recording' ? 'Stop and insert text' : 'Dictate'} (⇧⌘D)" ${voice === 'transcribing' ? 'disabled' : ''}>${icon('mic', { size: 15 })}</button>
      ${!running || text || files || voice === 'recording' ? `<button class="btn primary send" title="Send" ${text || files || voice === 'recording' ? '' : 'disabled'}>${icon('arrowUp', { size: 20, stroke: 2.25 })}</button>` : ''}${running ? `<button class="btn secondary send" title="Stop (⌘.)">${icon('stop', { size: 16 })}</button>` : ''}
    </div>
  </div>`;

const sidebar = ({ aitvaras = false, first = false, rows = null, notice = '', waiting = 1, page = '' } = {}) => h`
  <div class="sidebar">
    <div class="traffic"><span></span><span></span><span></span><button class="btn plain icon-only sm" title="Hide sidebar (⌃⌘S)">${icon('sidebar', { size: 14 })}</button></div>
    ${first ? '' : `<button class="aitvaras-row ${aitvaras ? 'selected' : ''}" title="Aitvaras: one chat above all projects">${dragon('headCut', 16, { fill: 'ember' })}<span class="name">Aitvaras</span><span class="wait-count" title="2 waiting for you">2</span></button>`}
    <button class="btn plain new-chat">${icon('compose')}New chat</button>
    <div class="scroll">${rows ?? h`
      <div class="project-box">${projectHead('Website', 'globe', { running: 1, waiting: 1 })}
      ${chatRow(chats[0], { selected: !aitvaras && !page })}${chatRow(chats[1])}${chatRow(chats[3])}
      <div class="show-more">Show more</div></div>
      <div class="project-box">${projectHead('Garden planner', 'home')}
      ${chatRow(chats[2])}${chatRow(chats[4])}${chatRow(chats[5])}</div>
      <div class="project-box">${projectHead('Recipes app', 'food', { waiting: 1, open: false, status: 'needs', says: '1 chat needs you' })}</div>
      <div class="project-box">${projectHead('Photo album', 'image', { running: 2, open: false, status: 'running', says: '2 chats are running' })}</div>
      <div class="project-box">${projectHead('Travel 2027', 'trip', { open: false })}</div>
`}</div>${notice}
    <div class="bottom-row">
      <button class="btn plain ${page === 'memory' ? 'is-on' : ''}" title="Memory">${icon('memory')}</button>
      <button class="btn plain with-count ${page === 'activity' ? 'is-on' : ''}" title="Activity${first && waiting ? `: ${waiting} waiting for you` : ''}">${icon('activity')}${first && waiting ? `<span class="wait-count">${waiting}</span>` : ''}</button>
      <span class="grow"></span>
      <button class="btn plain appearance-toggle" title="Switch appearance (⇧⌘L)"><span class="show-light">${icon('moon')}</span><span class="show-dark">${icon('sun')}</span></button>
      <button class="btn plain" title="New project">${icon('folderPlus')}</button>
      <button class="btn plain" title="Settings (⌘,)">${icon('settings')}</button></div>
  </div>`;

const appWindow = () => h`
  <div class="window" style="--backdrop: var(--backdrop-${state.backdrop})">
    <div class="backdrop"></div>
    <div class="sidebar-area">${sidebar({ first: true })}</div>
    <div class="content">
      <div class="header">${glyph('bug', 'running')}Fix flaky sync test <span class="sub">Website</span><button class="btn plain icon-only sm" title="Settings of Website">${icon('settings', { size: 14 })}</button></div>
      <div class="transcript"><div class="scroller"><div class="column">${transcriptBody()}</div></div>${composer()}</div>
    </div>
  </div>`;

section('shell', 'App shell and sidebar', 'Translucent sidebar over one app-wide backdrop gradient (picked in Settings > Appearance). The sun/moon button in the bottom row switches light and dark in one click (also ⇧⌘L); try it here. Projects are folders; several can be open; a collapsed folder shows the most urgent state inside it as one circle at its icon. The other sections (Memory, Activity, Settings) sit in a plain icon row at the bottom of the sidebar.', () => h`
  <div class="row" style="margin-bottom:10px"><span class="label">Backdrop</span><div class="presets" id="backdrops">${['dusk', 'ember', 'sea', 'moss', 'graphite'].map((b) => `<button class="p ${state.backdrop === b ? 'on' : ''}" data-b="${b}" title="${b}" style="background:linear-gradient(135deg, var(--backdrop-${b}))"></button>`)}</div></div>
  ${panes(() => appWindow(), { single: true })}`);

section('transcript', 'Message and prose column', 'One centered column for prose, tables and code: 800 pt at 13 pt text, sized in em so it grows with ⌘+. The composer is as wide. Press ⌘+ / ⌘− / ⌘0 on this page to try the chat text size.', () => h`
  <div class="row" style="margin-bottom:10px">
    <span class="label" id="col-now"></span>
    <span class="label" id="size-now"></span>
  </div>
  ${panes(() => h`<div class="content" style="height:620px;border-radius:var(--radius-lg);overflow:hidden;border:1px solid var(--color-line-separator)"><div class="transcript"><div class="scroller"><div class="column">${transcriptBody()}</div></div>${composer({ text: 'Also check the other timing tests' })}</div></div>`, { single: true })}`);

section('composer', 'Composer', 'One Liquid Glass panel over the transcript: light tint, strong blur, a rim light on top and a shade below, no border line. The controls sit directly on the glass. The chips read device, model, mode; Plan joins as a fourth later. Full access gets the risk color and counts down its 60 minutes. When the row gets narrow, the effort goes, then the account’s name; then long names are shortened, then usage folds, then the chips drop to icons. Send is the largest control; while a turn runs, Stop stands beside it, Send goes into the running turn, and the arrow beside Send holds the other ways. Next to it: the 5-hour and weekly limits (green, then yellow from 50%, red from 85%) and how full the chat’s context is.', () => panes(() => h`
  <div class="stack">
    <div class="label">Agent marks: the glyph says where the agent runs (cloud, this device, your server), the name says who it is. Neutral by default; the user can pick a color or any icon, including an image of their own.</div>
    <div class="row" style="gap:8px">
      <span class="chip"><span class="agent-mark">${icon('cloud', { stroke: 2.25 })}</span>Claude, Opus</span>
      <span class="chip"><span class="agent-mark">${icon('cloud', { stroke: 2.25 })}</span>Codex, GPT</span>
      <span class="chip"><span class="agent-mark">${icon('chip', { stroke: 2.25 })}</span>Local, Qwen 3</span>
      <span class="chip"><span class="agent-mark">${icon('server', { stroke: 2.25 })}</span>Server, Llama</span>
      <span class="chip"><span class="agent-mark user-color" style="--mark:#2E8B8B">${icon('cloud', { stroke: 2.25 })}</span>Claude, user color</span>
      <span class="chip"><span class="agent-mark user-image"></span>User's own image</span>
    </div>
    <div class="row"><button class="btn secondary sm" id="composer-grow">Expand</button><span class="label">Compact ↔ expanded: only the editor height moves (spring.smooth); the controls stay attached to the bottom.</span></div>
    <div class="transcript" id="composer-anim" style="flex:none;height:260px;border-radius:var(--radius-lg);border:1px solid var(--color-line-separator)"><div class="scroller" style="padding:12px 20px"><div class="column"><p>The merge sometimes takes longer than the fixed wait, so the check runs too early.</p></div></div>${composer({ text: 'Also check the other timing tests' })}</div>
    <div class="label">Drag the corner of this one to resize it: the effort goes first, then long device and model names are shortened; when the row still doesn’t fit, usage folds into the mini capsule, then the chips lose their labels.</div>
    <div class="resizable"><div class="transcript" style="flex:none;height:150px;border-radius:var(--radius-lg);border:1px solid var(--color-line-separator)"><div class="scroller" style="padding:12px 20px"><div class="column"><p>The merge sometimes takes longer than the fixed wait, so the check runs too early. A 5 s timeout fails the test with a clear message if the event never comes.</p></div></div>${composer({ text: 'Resize me' })}</div></div>
    ${[['Empty, Auto', {}], ['Typing, Ask, with the later Plan chip', { text: 'Summarize the open review comments', focused: true, mode: 'ask', how: true, five: 22, week: 58 }], ['A new chat in a git project where another chat runs: “Own worktree” is on', { text: 'Update the dependencies', worktree: true }], ['Full access, running', { running: true, mode: 'full', device: 'Home server', deviceIcon: 'server' }], ['Full access without a time limit: the x ends it', { running: true, mode: 'open', text: 'And then run the tests' }], ['A local model (later): no limits, so only the context', { local: true }], ['Long names are shortened before usage folds', { device: 'Studio computer upstairs', deviceIcon: 'server', model: 'Local coding model 70B instruct', text: 'Summarize the open review comments' }], ['An additional account names itself, and the model has a limit of its own', { account: 'Work', own: ['Opus', 88], text: 'Summarize the open review comments' }], ['Dictation: the mic, the sound wave and the time stand in the editor’s place; Send ends it and sends', { voice: 'recording' }], ['Dictation during a turn', { voice: 'recording', running: true }], ['The recording becomes text', { voice: 'transcribing' }], ['The speech model is on its way', { strip: dictationLine('Speech model: 210 of 669 MB', 'Pause') }], ['A recording a call cut off', { text: 'And the tests', strip: dictationLine('The recording was interrupted (0:42).', 'Try Again', 'Delete') }], ['Narrow', { narrow: true, text: 'Short window' }]].map(([l, o]) => h`<div class="label">${l}</div>
      <div class="transcript" style="flex:none;height:150px;border-radius:var(--radius-lg);border:1px solid var(--color-line-separator)"><div class="scroller" style="padding:12px 20px"><div class="column"><p>The merge sometimes takes longer than the fixed wait, so the check runs too early. A 5 s timeout fails the test with a clear message if the event never comes. On CI all 20 runs passed after the change.</p></div></div>${composer(o)}</div>`)}
  </div>`));

section('cards', 'Approval, plan, question, proposal, memory and result cards', 'Every card reads the same way: what it wants, the thing itself, the answer. An amber card waits for you, a red one is also risky. Once decided, a card becomes a quiet line.', () => panes(() => h`<div class="stack">${allCards()}</div>`));

section('activity', 'Activity panel', 'The run plays live (Replay restarts it). The collapse button in the header turns the panel into the working pill, which keeps showing the current sentence and the time; click the pill to open the panel again. The panel opens by default whenever a run has one. It sits in the chat, right after your message, and keeps one size for the whole run, so nothing below or above it moves while it works; everything inside moves with transforms and fades only. When the run finishes, the agent writes its summary below the panel, and the panel stays in the chat as the record of the run. From the top: progress and the plan; the tool bar, where each tool call lands as a bubble; the stage, with the live view of the current action, which shrinks into its bubble when it ends, and between actions the model\u2019s thinking; and one narration sentence. History swaps into the stage. Calls faster than the animation are batched into one view and one bubble with a count, or land as an icon only.', () => h`
  ${panes(() => h`<div class="act-frame">
    <div class="transcript"><div class="scroller"><div class="column">
      <div class="user-msg"><div>Can you find out why the sync test fails on CI only?</div></div>
      ${panelHtml()}
      <div class="after-panel"></div>
    </div></div>${composer({ running: true, text: '' })}</div>
  </div>`)}
  <div class="label" style="margin-top:10px">A task too small for a panel (one action) shows only the pill, without the expand icon:</div>
  ${panes(() => h`<div class="column" style="margin:0">${workingPill('Renaming the chat to “Sync test fix”', 3)}</div>`)}
  <div class="label" style="margin-top:10px">A step that failed:</div>
  ${panes(() => h`<div class="activity">
    <ul class="steps" style="padding-top:8px"><li class="done"><span class="mark">${dotGlyph('check')}</span>Fetch the usage data</li><li class="failed"><span class="mark">${dotGlyph('exclamation')}</span>Render the chart: the data file is empty</li></ul>
  </div>`)}`);

// ---------- Aitvaras (the dispatcher): one chat above all projects ----------
// Feature: docs/features/dispatcher.md ("A clean chat, cards on request",
// "Inputs from the app"). Spec: design/components/aitvaras-chat.md.
// Nothing is pushed into the transcript: two counts in the header open the
// waiting list and the inbox on demand, and cards appear only in answers.

const waitItem = (project, chat, what, glyphName) => `<div class="wait-item">${glyph(glyphName, 'needs')}<div class="wait-text"><span class="where">${project} › ${chat}</span><span class="what">${what}</span></div><button class="btn secondary sm">Deny</button><button class="btn primary sm">Approve</button></div>`;
const inboxItem = (ic, kind, text, when, tone = '') => `<div class="inbox-item ${tone}"><span class="em-icon">${icon(ic, { size: 12 })}</span><div class="wait-text"><span class="what"><b>${kind}</b> ${text}</span><span class="where">${when}</span></div></div>`;

const headerCounts = () => `<span class="ai-counts">
  <button class="count-chip waiting" data-pop="waiting" aria-expanded="false" title="Waiting for you"><span class="needs-dot"></span>2 waiting</button>
  <button class="count-chip inbox" data-pop="inbox" aria-expanded="false" title="Inbox">${icon('inbox', { size: 12 })}1 new</button>
</span>`;
const popovers = () => `
  <div class="ai-popover glass" data-pop="waiting" hidden><div class="pop-head">Waiting for you</div>
    ${waitItem('Website', 'Draft release notes', 'Run <code>npm run build &amp;&amp; npm test</code>', 'doc')}
    ${waitItem('Garden planner', 'Plan the week', 'Add 3 events to the calendar “Garden”', 'calendar')}</div>
  <div class="ai-popover glass" data-pop="inbox" hidden><div class="pop-head">Inbox<span class="pop-sub">read when you ask or open it</span></div>
    ${inboxItem('calendar', 'Meeting finished', 'Weekly planning, summary and 3 action items', 'today, 11:30')}
    ${inboxItem('exclamation', 'Automation failed', 'Nightly backup, exit code 1', 'today, 02:14', 'failed')}</div>`;

const delegationCard = ({ project, mode, chatName, agent, agentGlyph, device, deviceIcon, policy, risky, brief }) => {
  const down = icon('chevronsUpDown', { size: 12, cls: 'dim' });
  return card('send', `Delegate to ${project}`, h`
    <div class="seg dl-seg"><button aria-pressed="${mode === 'new'}">New chat</button><button aria-pressed="${mode === 'continue'}">${mode === 'continue' ? `Continue in “${chatName}”` : 'Continue in…'}</button></div>
    <div class="brief" contenteditable="true" spellcheck="false" aria-label="The first message in the chat">${brief}</div>
    <div class="ask-chips"><span class="chip">${icon(deviceIcon, { size: 13, cls: 'dim' })}${device}${down}</span><span class="chip"><span class="agent-mark">${icon(agentGlyph, { stroke: 2.25 })}</span>${agent}${down}</span><span class="chip ${risky ? 'risk' : ''} static">${icon(risky ? 'shieldAlert' : 'shield', { size: 13, cls: risky ? '' : 'dim' })}${policy}</span></div>`,
  '<button class="btn plain">Dismiss</button><button class="btn primary">Start</button>', { sub: 'You can edit the first message', cls: 'delegation' });
};
// An approval from another chat, shown inside an answer: the same card as in
// its own chat, with where it comes from.
const approvalInAnswer = (where, title, detail) => card(title === 'Run a command' ? 'terminal' : 'calendar', title, title === 'Run a command' ? command(detail) : `<p>${detail}</p>`,
  '<button class="btn secondary">Deny</button><button class="btn primary">Approve</button>', { sub: where });

const queuedMsg = (text, device) => `<div class="user-msg queued"><div>${text}</div><span class="queued-note">${icon('clock', { size: 12 })}Queued, delivers when ${device} is online</span></div>`;
const sharedMsg = () => `<div class="user-msg shared"><div><span class="shared-from">${icon('shareOut', { size: 12 })}Shared from Safari</span><span class="shared-card"><b>Spring planting calendar for small gardens</b><span>example.org</span></span>Add this to the garden project’s reading list.</div></div>`;

const aitvarasTranscript = (demo) => demo === 'clean' ? h`
    <div class="user-msg"><div>I want to start learning Spanish before the trip. What would a realistic plan for 8 weeks look like?</div></div>
    <p>Three short sessions a week works better than one long one. A plan that fits evenings:</p>
    <ul><li>Weeks 1 to 3: pronunciation and the 300 most common words, 20 minutes a day.</li><li>Weeks 4 to 6: travel situations (directions, food, tickets) as short dialogues.</li><li>Weeks 7 and 8: speaking practice, one conversation a week.</li></ul>
    <p>Should I set this up as a project, so an agent can keep the plan and the vocabulary lists?</p>
    ${suggested(['Make week 1 a list I can tick off', 'Find a conversation partner online'])}`
  : h`
    <div class="user-msg"><div>What needs me right now?</div></div>
    <p>Two approvals are waiting, both small:</p>
    ${approvalInAnswer('Website › Draft release notes', 'Run a command', 'npm run build &amp;&amp; npm test')}
    ${approvalInAnswer('Garden planner › Plan the week', 'Add 3 calendar events', 'Calendar “Garden”: Mon, Wed, Fri 18:00, “Sow tomatoes”')}
    <div class="user-msg"><div>And what came out of the planning meeting?</div></div>
    <p>Three action items. Two belong to the garden project, so I’d hand them over there:</p>
    ${delegationCard({ project: 'Garden planner', mode: 'new', agent: 'Claude, Opus', agentGlyph: 'cloud', device: 'This Mac', deviceIcon: 'laptop', policy: 'Ask before changes', risky: false, brief: 'Turn the 2 garden action items from the weekly planning meeting (summary attached) into tasks, each with an owner and a due date if the summary names one.' })}
    ${sharedMsg()}
    <p>Added to the reading list of Garden planner.</p>
    ${queuedMsg('Remind me what’s left on the garden plan tonight.', 'Home server')}`;

const aitvarasView = () => h`
  <div class="header ai-header">${dragon('headCut', 16, { fill: 'ember' })}Aitvaras <span class="sub">All projects</span><span class="grow"></span>${headerCounts()}</div>
  ${popovers()}
  <div class="transcript"><div class="scroller"><div class="column">${aitvarasTranscript(state.aitvarasDemo)}</div></div>${composer({ text: '', placeholder: 'Ask Aitvaras' })}</div>`;

const dispatcherWindow = () => h`
  <div class="window aitvaras-demo" data-view="aitvaras" style="--backdrop: var(--backdrop-${state.backdrop})">
    <div class="backdrop"></div>
    <div class="sidebar-area">${sidebar({ aitvaras: true })}</div>
    <div class="content views">
      <div class="view view-aitvaras">${aitvarasView()}</div>
      <div class="view view-chat" hidden><div class="header">${glyph('bug', 'running')}Fix flaky sync test <span class="sub">Website</span></div>
        <div class="transcript"><div class="scroller"><div class="column">${transcriptBody()}</div></div>${composer()}</div></div>
    </div>
  </div>`;

section('aitvaras', 'Aitvaras chat (one chat above all projects)', 'A clean chat: nothing is pushed into it. Two small counts in the header, “2 waiting” (also on the sidebar button) and the inbox, open their lists on press. Cards (approvals, proposals, delegations) appear only inside an answer, for example when you ask what needs you. App events (a finished meeting, a failed automation) wait in the inbox until you ask or open it; something you share counts as your own message. Press the Aitvaras button or a chat row to switch views (interface motion). On Android this view is the start screen.', () => h`
  <div class="row" style="margin-bottom:10px"><div class="seg" id="ai-demo">${[['clean', 'A new topic'], ['answer', 'Asked what needs me']].map(([v, l]) => `<button data-ai="${v}" aria-pressed="${state.aitvarasDemo === v}">${l}</button>`).join('')}</div><span class="label">Press “2 waiting” or “1 new” in the header for the lists.</span></div>
  ${panes(() => dispatcherWindow(), { single: true })}
  <div class="label" style="margin:14px 0 6px">Quick input from the overlay shortcut: a floating glass field that sends to Aitvaras.</div>
  ${panes(() => h`<div class="overlay-stage"><div class="quick-input glass">${dragon('headCut', 18, { fill: 'ember' })}<span class="qi-text">Remind me what’s left on the garden plan</span><span class="qi-hint">Return to send, Esc to close</span></div></div>`)}`);

section('empty', 'Empty states', 'Ember artwork is allowed here. One sentence and at most one primary action.', () => panes(() => h`
  <div class="row" style="align-items:stretch">
    <div class="empty" style="flex:1"><div class="dragon-mark"></div><h3>No chats in this project yet</h3><p>Start one and it shows up in the sidebar.</p><button class="btn primary">New chat</button></div>
    <div class="empty" style="flex:1"><div class="dragon-mark" style="filter:grayscale(1);opacity:.5"></div><h3>Nothing remembered yet</h3><p>Facts appear here as you chat. You can edit or forget each one.</p></div>
  </div>
  <div class="label" style="margin:10px 0 6px">A new chat: nothing but the composer, ready to type</div>
  <div class="transcript" style="flex:none;height:220px;border-radius:var(--radius-lg);border:1px solid var(--color-line-separator)"><div class="empty" style="padding-top:44px"><p>Ask Claude or Codex to do something in Garden planner.</p></div>${composer({})}</div>`));

const dragon = (variant, px, { mirror = false, fill = '' } = {}) => `<span class="dmask ${fill}" style="--src:url(assets/dragon/${variant}${mirror ? '-mirrored' : ''}.svg);width:${px}px;height:${px}px" title="${variant}${mirror ? ', mirrored' : ''} at ${px} pt"></span>`;

// Retina sizes in pt: the master from 40 pt up, the head cut below.
const pickVariant = (px) => (px >= 40 ? 'mark' : 'headCut');

section('brand', 'Dragon mark', 'Chosen: the master from 40 pt up, and below that the head cut, the master cut to a circle around the head. It is cut from the master, not redrawn; a crisp 16 pt version may still get hand work on the vector. The pixel check shows how each one really rasterizes.', () => panes(() => {
  const sizes = [64, 32, 24, 20, 16];
  const row = (label, variant, opts = {}) => h`<span class="label">${label}</span>${sizes.map((px) => `<div class="cell">${dragon(variant === 'auto' ? pickVariant(px) : variant, px, opts)}</div>`)}`;
  return h`<div class="stack">
    <div class="ladder" style="grid-template-columns:140px repeat(5, 72px)"><span></span>${sizes.map((px) => `<span class="label" style="text-align:center">${px} pt</span>`)}
      ${row('Master', 'mark')}
      ${row('Head cut', 'headCut')}
      ${row('By size (proposal)', 'auto')}
      ${row('By size, ember', 'auto', { fill: 'ember' })}
      ${row('By size, mirrored', 'auto', { mirror: true })}
    </div>
    <div class="row" style="gap:18px;margin-top:6px">
      <div class="row" style="gap:8px">${dragon('headCut', 16)}<span>Menu bar idle (template)</span></div>
      <div class="row" style="gap:8px">${dragon('headCut', 16, { fill: 'running' })}<span>Menu bar running</span></div>
      <div class="row" style="gap:8px">${dragon('headCut', 24, { fill: 'ember' })}<span class="title" style="font-weight:600">Aitvaras</span><span class="label">sidebar or About header</span></div>
    </div>
    <div class="label" style="margin-top:6px">Pixel check: each one rasterized at its real pixel size and enlarged without smoothing (16 pt on Retina is 32 px).</div>
    <div class="pxcheck row" style="align-items:flex-end"></div>
  </div>`;
}));

section('appicon', 'App icon', 'Chosen: the head zoomed 1.3×, ember gradient on night, facing right, on the macOS icon grid (824 of 1024, continuous corners). The face keeps a margin; the mane runs off the tile.', () => panes(() => {
  const tile = (px) => {
    const sq = Math.round(px * 0.805);
    const shift = Math.round(sq * 0.1);
    return `<div class="appicon" style="width:${px}px;height:${px}px"><div class="sq" style="width:${sq}px;height:${sq}px;background:var(--palette-brand-night);overflow:hidden;place-items:center start"><span style="display:block;margin-left:-${shift}px">${dragon('head', sq, { fill: 'ember' })}</span></div></div>`;
  };
  return h`<div class="appicons"><div class="appicon-set"><div class="sizes">${tile(256)}${tile(128)}${tile(64)}${tile(32)}${tile(16)}</div><span class="label">256, 128, 64, 32 and 16 pt</span></div></div>`;
}));

// ---------- token resolution (live edits) ----------

const refRe = /^\{([\w.]+)\}$/;
function sourceOf(t, mode) {
  const e = state.edits.get(t.key);
  if (e && e[t.modal ? mode : 'light'] !== undefined) return e[t.modal ? mode : 'light'];
  return mode === 'dark' ? t.sourceDark : t.sourceLight;
}
function resolve(value, mode, depth = 0) {
  if (depth > 10) return value;
  if (typeof value === 'string') {
    const m = value.match(refRe);
    if (!m) return value;
    const t = state.byKey.get(m[1]);
    return t ? resolve(sourceOf(t, mode), mode, depth + 1) : value;
  }
  if (Array.isArray(value)) return value.map((v) => resolve(v, mode, depth + 1));
  if (value && typeof value === 'object') return Object.fromEntries(Object.entries(value).map(([k, v]) => [k, resolve(v, mode, depth + 1)]));
  return value;
}
function cssValue(t, v) {
  switch (t.type) {
    case 'gradient': return v.map((s) => `${s.color} ${Math.round(s.position * 1000) / 10}%`).join(', ');
    case 'fontFamily': return v.map((f) => (/\s/.test(f) ? `"${f}"` : f)).join(', ');
    case 'cubicBezier': return `cubic-bezier(${v.join(', ')})`;
    case 'shadow': return `${v.offsetX} ${v.offsetY} ${v.blur} ${v.spread} ${v.color}`;
    case 'spring': return cssLinear(v);
    default: return String(v);
  }
}
function applyLive() {
  const decl = (mode, onlyModal) => state.tokens.filter((t) => !onlyModal || t.modal).map((t) => `--${t.name}: ${cssValue(t, resolve(sourceOf(t, mode), mode))};${t.type === 'spring' ? `--${t.name}-duration: ${Math.round(settle(resolve(sourceOf(t, mode), mode)) * 1000)}ms;` : ''}`).join('');
  const chat = state.chatSize ? `.column, .composer { --chat-size: ${state.chatSize}px; }` : '';
  document.getElementById('live-tokens').textContent = state.edits.size
    ? `:root, [data-theme="light"] {${decl('light', false)}} [data-theme="dark"] {${decl('dark', true)}} ${chat}` : chat;
  updateReadouts();
  scheduleCheck();
}

// ---------- controls ----------

const toHex = (c) => {
  const s = String(c);
  if (/^#[0-9a-f]{6}$/i.test(s)) return s;
  const m = s.match(/rgba?\(([\d.]+),\s*([\d.]+),\s*([\d.]+)/);
  return m ? `#${[m[1], m[2], m[3]].map((n) => Math.round(+n).toString(16).padStart(2, '0')).join('')}` : '#000000';
};
const groupOf = (t) => (t.key.startsWith('color.') ? `color.${t.path[1]}` : t.path[0]);

function renderControls() {
  const el = document.getElementById('controls');
  const groups = new Map();
  for (const t of state.tokens) {
    if (t.type === 'fontFamily' || t.type === 'fontWeight' || t.type === 'cubicBezier' || t.type === 'shadow' || t.type === 'spring') continue;
    if (!groups.has(groupOf(t))) groups.set(groupOf(t), []);
    groups.get(groupOf(t)).push(t);
  }
  const mode = state.editMode;
  const field = (t) => {
    const src = sourceOf(t, mode);
    const val = resolve(src, mode);
    const id = `tok-${t.name}`;
    let input;
    if (t.type === 'color') {
      input = /^#[0-9a-f]{6}$/i.test(val) ? `<input type="color" id="${id}" data-key="${t.key}" value="${val}">`
        : `<input type="text" id="${id}" data-key="${t.key}" value="${val}">`;
    } else if (t.type === 'gradient') {
      input = `<span class="stops">${val.map((s, i) => `<input type="color" data-key="${t.key}" data-stop="${i}" value="${toHex(s.color)}" title="stop ${i + 1}">`).join('')}</span>`;
    } else if (t.type === 'dimension' || t.type === 'duration' || t.type === 'number') {
      input = `<input type="number" id="${id}" data-key="${t.key}" step="${t.type === 'number' ? 0.01 : 1}" value="${parseFloat(val)}">`;
    }
    return `<div class="tok ${state.edits.has(t.key) ? 'edited' : ''}"><label class="k" for="${id}">${t.key}${t.modal ? '' : ''}</label>${input ?? ''}${t.description ? `<div class="d">${t.description}</div>` : ''}</div>`;
  };
  el.innerHTML = h`
    <h2>Token controls</h2>
    <div class="status" id="save-status">${state.writable ? 'Edits apply live. Save writes design/tokens and regenerates the code.' : 'Read-only: run <code>make catalog</code> to save edits.'}</div>
    <div class="row" style="margin-bottom:8px">
      <div class="seg" id="edit-mode"><button data-v="light" aria-pressed="${mode === 'light'}">Edit light</button><button data-v="dark" aria-pressed="${mode === 'dark'}">Edit dark</button></div>
      <button class="btn primary sm" id="save" ${state.writable && state.edits.size ? '' : 'disabled'}>Save ${state.edits.size || ''}</button>
      <button class="btn plain sm" id="reset" ${state.edits.size ? '' : 'disabled'}>Reset</button>
    </div>
    ${[...groups].map(([g, list]) => `<details ${['color.state', 'radius', 'chatRatio'].includes(g) ? 'open' : ''}><summary>${g}</summary>${list.map(field).join('')}</details>`)}`;
}

function onControlInput(e) {
  const input = e.target;
  const t = state.byKey.get(input.dataset.key);
  if (!t) return;
  const slot = t.modal ? state.editMode : 'light';
  const edit = state.edits.get(t.key) ?? {};
  let value;
  if (t.type === 'gradient') {
    value = structuredClone(resolve(sourceOf(t, slot), slot));
    value[+input.dataset.stop].color = input.value.toUpperCase();
  } else if (t.type === 'color') value = input.type === 'color' ? input.value.toUpperCase() : input.value;
  else if (t.type === 'dimension') value = `${input.value}px`;
  else if (t.type === 'duration') value = `${input.value}ms`;
  else value = Number(input.value);
  edit[slot] = value;
  state.edits.set(t.key, edit);
  input.closest('.tok')?.classList.add('edited');
  const save = document.getElementById('save');
  if (save) { save.disabled = !state.writable; save.textContent = `Save ${state.edits.size}`; }
  document.getElementById('reset').disabled = false;
  applyLive();
}

async function save() {
  const edits = [...state.edits].flatMap(([key, e]) => Object.entries(e).map(([mode, value]) => ({ key, mode, value })));
  const status = document.getElementById('save-status');
  status.textContent = 'Saving…';
  const res = await fetch('/api/tokens', { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ edits }) });
  const body = await res.json();
  if (!res.ok) { status.textContent = `Not saved: ${body.error}`; return; }
  await loadTokens();
  state.edits.clear();
  document.querySelector('link[href*="tokens.css"]').href = `../generated/css/tokens.css?${Date.now()}`;
  applyLive();
  renderControls();
  document.getElementById('save-status').textContent = `Saved to ${body.saved.join(', ')} and regenerated.`;
}

// ---------- page ----------

function updateReadouts() {
  const size = state.chatSize ?? parseFloat(resolve(sourceOf(state.byKey.get('chat.size'), 'light'), 'light'));
  const em = Number(resolve(sourceOf(state.byKey.get('chatRatio.columnWidth'), 'light'), 'light'));
  const col = document.getElementById('col-now');
  if (col) col.textContent = `Now: ${em} em = ${Math.round(em * 13)} pt at 13 pt`;
  const sz = document.getElementById('size-now');
  if (sz) sz.textContent = `chat text ${size} pt`;
}

const loadImage = (src) => new Promise((r) => { const i = new Image(); i.onload = () => r(i); i.src = src; });
async function renderPixelChecks() {
  for (const box of document.querySelectorAll('.pxcheck')) {
    const color = getComputedStyle(box).color;
    for (const [v, px] of [['mark', 32], ['headCut', 32], ['mark', 16], ['headCut', 16]]) {
      const svg = await (await fetch(`assets/dragon/${v}.svg`)).text();
      const img = await loadImage(`data:image/svg+xml,${encodeURIComponent(svg.replaceAll('currentColor', color))}`);
      const c = document.createElement('canvas'); c.width = px; c.height = px; c.getContext('2d').drawImage(img, 0, 0, px, px);
      const k = Math.round(96 / px); const big = document.createElement('canvas'); big.width = big.height = px * k;
      const b = big.getContext('2d'); b.imageSmoothingEnabled = false; b.drawImage(c, 0, 0, px * k, px * k);
      const cell = document.createElement('div'); cell.className = 'stack'; cell.style.gap = '4px';
      const label = document.createElement('span'); label.className = 'label'; label.textContent = `${v}, ${px} px`;
      cell.append(big, label); box.append(cell);
    }
  }
}

// When the row does not fit, step down:
// 0. the model chip drops the effort, then the account's name; then long
//    device and model names are shortened, and no other control shrinks;
// 1. usage and context fold into the 2 x 2 mini capsule;
// 2. the model and access chips drop their labels (icon only, tooltip).
// This is "pick the first layout that fits" (SwiftUI ViewThatFits, a
// measure-and-choose row on Android), not fixed breakpoints, so it follows
// longer model names and bigger text.
const fitSteps = ['no-effort', 'no-account', 'compact-usage', 'compact-labels'];
function fitComposer(c) {
  const row = c.querySelector('.controls-row');
  c.querySelectorAll('[style*="min-width"]').forEach((el) => { el.style.minWidth = ''; });
  c.classList.remove(...fitSteps);
  // A name gives way down to `composer.nameMin`, a shorter one not at all.
  const least = parseFloat(getComputedStyle(c).getPropertyValue('--composer-name-min'));
  const named = [...c.querySelectorAll('.chip-name')].map((name) => name.parentElement);
  const tooWide = () => row.scrollWidth > row.clientWidth;
  for (const chip of named) {
    chip.style.width = '';
    chip.style.flex = 'none';
  }
  const [folds, steps] = [fitSteps.slice(2), fitSteps.slice(0, 2)];
  for (const step of steps) if (tooWide()) c.classList.add(step);
  for (const chip of named) {
    const cut = Math.max(0, chip.querySelector('.chip-name').scrollWidth - least);
    chip.style.minWidth = `${chip.getBoundingClientRect().width - cut}px`;
    chip.style.flex = '';
  }
  for (const step of folds) {
    if (!tooWide()) break;
    c.classList.add(step);
    if (step === 'compact-labels') for (const chip of named) chip.style.minWidth = '';
  }
  snapWidths(c);
  // Whole pixels for what is left of the names, too.
  const dpr = window.devicePixelRatio || 1;
  // Rounded down, a name that has room would lose letters.
  const round = row.querySelector(':scope > .grow').clientWidth > named.length ? Math.ceil : Math.floor;
  for (const chip of named) {
    const width = round(chip.getBoundingClientRect().width * dpr) / dpr;
    chip.style.flex = 'none';
    chip.style.minWidth = '';
    chip.style.width = `${width}px`;
  }
}
const composerObserver = new ResizeObserver((entries) => { for (const e of entries) fitComposer(e.target); scheduleCheck(); });
function fitComposers(root) {
  composerObserver.disconnect();
  for (const c of root.querySelectorAll('.composer')) { fitComposer(c); composerObserver.observe(c); }
}

// Icons are centered on what they draw, not on their 24 pt design box:
// many symbol paths sit off center in that box (an exclamation mark is drawn
// high, a paperclip leans). Every icon's viewBox is shifted so the drawing's
// bounding box is centered; native apps get the same from SF Symbols /
// Material Symbols alignment and from dotGlyph-style shapes.
function centerIcons(root) {
  for (const svg of root.querySelectorAll('svg.icon')) {
    const b = svg.getBBox();
    if (!b.width && !b.height) continue;
    const cx = b.x + b.width / 2;
    const cy = b.y + b.height / 2;
    svg.setAttribute('viewBox', `${cx - 12} ${cy - 12} 24 24`);
  }
}

// The guard: every glyph that sits in a shape (dot, mark, round or square
// button, tile, chip) must have its drawing centered in that shape to within
// a quarter point. Failures are listed in a red bar at the top of the page
// and in the console, so an off-center icon cannot go unnoticed.
const CENTER_TOLERANCE = 0.25;
function checkCentering(root) {
  const bad = [];
  const containers = '.badge, .mark, .send, .agent-mark, .tile, .btn.icon-only, .bottom-row .btn, .context-pill, .bubble, .pick, .svc-icon, .h-icon, .w-expand, .head .collapse, .em-icon, .gl, .gp-cell, .s-tile, .s-x, .ask-tile, .ph-round, .ph-orb, .ph-attach, .ph-plus';
  for (const box of root.querySelectorAll(containers)) {
    const svg = [...box.querySelectorAll(':scope > svg, :scope > span > svg')].find((x) => x.getBoundingClientRect().width);
    if (!svg || !svg.getBoundingClientRect().width) continue;
    const r = svg.getBoundingClientRect();
    const b = svg.getBBox();
    const vb = svg.viewBox.baseVal;
    const k = r.width / vb.width;
    const gx = r.left + (b.x + b.width / 2 - vb.x) * k;
    const gy = r.top + (b.y + b.height / 2 - vb.y) * k;
    const c = box.getBoundingClientRect();
    const isPill = box.matches('.context-pill');
    const dx = isPill ? 0 : gx - (c.left + c.width / 2);
    const dy = gy - (c.top + c.height / 2);
    if (Math.abs(dx) > CENTER_TOLERANCE || Math.abs(dy) > CENTER_TOLERANCE) {
      bad.push(`${box.className.trim()} in #${box.closest('section')?.id}: off by ${dx.toFixed(2)}, ${dy.toFixed(2)} pt`);
    }
    // Small shapes must sit on whole device pixels, or the glyph is smeared
    // unevenly across pixels and looks off center even when the math is right.
    if (c.width <= 40) {
      const dpr = window.devicePixelRatio || 1;
      const off = (v) => Math.abs(v * dpr - Math.round(v * dpr)) > 0.02;
      if (off(c.left) || off(c.top) || off(c.width) || off(c.height) || off(r.left) || off(r.top)) {
        bad.push(`${box.className.trim()} in #${box.closest('section')?.id}: not on the pixel grid (${c.left.toFixed(2)}, ${c.top.toFixed(2)}, ${c.width.toFixed(2)} × ${c.height.toFixed(2)} at ${dpr}x)`);
      }
    }
  }
  let bar = document.getElementById('centering-failures');
  if (bad.length) {
    console.error('Off-center glyphs:\n' + bad.join('\n'));
    if (!bar) { bar = document.createElement('div'); bar.id = 'centering-failures'; document.querySelector('main').prepend(bar); }
    bar.textContent = `${bad.length} glyph(s) off center: ${bad.slice(0, 5).join(', ')}${bad.length > 5 ? ' …' : ''}`;
  } else bar?.remove();
  return bad;
}
window.checkCentering = () => checkCentering(document.getElementById('sections'));
let checkTimer;
// Layout is checked at rest: springs pass through fractional sizes while
// they move, so wait until no finite animation is running.
const moving = () => document.getAnimations().some((x) => x.playState === 'running' && x.effect?.getComputedTiming().iterations !== Infinity);
const scheduleCheck = () => { clearTimeout(checkTimer); checkTimer = setTimeout(() => (moving() ? scheduleCheck() : window.checkCentering()), 150); };
window.addEventListener('resize', scheduleCheck);

// Text-sized controls (chips, pills, text buttons) take whole device pixels:
// text widths are fractional, and every control after one in a row would
// otherwise sit between pixels. Native layout rounds the same way.
function snapWidths(root) {
  const dpr = window.devicePixelRatio || 1;
  for (const el of root.querySelectorAll('.chip:not(:has(> .chip-name)), .s-popup, .s-att, .s-tag, .usage .seg, .btn:not(.icon-only):not(.send), .context-pill')) {
    el.style.minWidth = '';
    const w = el.getBoundingClientRect().width;
    if (w) el.style.minWidth = `${Math.ceil(w * dpr) / dpr}px`;
  }
}

// Wrap bare text in chips, pills and buttons so CSS can center it on the
// capitals (see .t in catalog.css).
function wrapLabels(root) {
  for (const el of root.querySelectorAll('.chip, .btn, .usage .k, .usage .v')) {
    for (const n of [...el.childNodes]) {
      if (n.nodeType === 3 && n.textContent.trim()) { const t = document.createElement('span'); t.className = 't'; t.textContent = n.textContent; n.replaceWith(t); }
    }
    if (el.matches('.usage .k, .usage .v')) el.classList.add('t');
  }
}

function render() {
  const groups = state.platform === 'android' ? phoneGroups : navGroups;
  const shown = new Set(groups.flatMap(([, ids]) => ids));
  document.getElementById('nav').innerHTML = groups.map(([title, ids]) => `<div class="nav-group"><b>${title}</b>${ids.map((id) => sections.find((s) => s.id === id)).filter(Boolean).map((s) => `<a href="#${s.id}">${s.title}</a>`).join('')}</div>`).join('');
  const only = new URLSearchParams(location.search).get('section'); // ?section=<id> shows just that one
  document.getElementById('sections').innerHTML = sections.filter((s) => (only ? s.id === only : shown.has(s.id))).map((s) => h`<section class="block" id="${s.id}"><h2>${s.title}</h2><p class="lead">${s.lead}</p>${s.body()}</section>`).join('');
  updateReadouts();
  wrapLabels(document.getElementById('sections'));
  snapWidths(document.getElementById('sections'));
  fitComposers(document.getElementById('sections'));
  centerIcons(document);
  scheduleCheck();
  document.querySelectorAll('.live-panel').forEach((p) => play(p));
  renderPixelChecks();
}

addSurfaces({ h, section, panes, icon, glyph, badgeHtml, dotGlyph, chatRow, chats, sidebar, composer, dragon, state, workingPill, transcriptBody, glyphIcon: (n, s) => icon(`glyph:${n}`, { size: s }) });
addPhone({ section, panes, icon, badgeHtml, soundWave, state, polish: (el) => { wrapLabels(el); snapWidths(el); centerIcons(el); scheduleCheck(); } });
{
  const order = [...navGroups, ...phoneGroups].flatMap(([, ids]) => ids);
  sections.sort((a, b) => order.indexOf(a.id) - order.indexOf(b.id));
}
// Redraws one section in place, so a press in it doesn't restart the others.
function renderSection(id) {
  const s = sections.find((x) => x.id === id);
  const el = document.getElementById(id);
  el.innerHTML = `<h2>${s.title}</h2><p class="lead">${s.lead}</p>${s.body()}`;
  wrapLabels(el); snapWidths(el); fitComposers(document.getElementById('sections')); centerIcons(el); scheduleCheck();
}

let glyphSet = { glyphs: [], categories: [], fallback: 'chat' };
async function loadGlyphs() {
  glyphSet = await (await fetch(`../generated/catalog/glyphs.json?${Date.now()}`)).json();
  addGlyphs(glyphSet.glyphs);
}

async function loadTokens() {
  const data = await (await fetch(`../generated/catalog/tokens.json?${Date.now()}`)).json();
  state.tokens = data.tokens;
  state.byKey = new Map(data.tokens.map((t) => [t.key, t]));
}

function setColumnWidth(pt) {
  const t = state.byKey.get('chatRatio.columnWidth');
  state.edits.set(t.key, { light: Math.round((pt / 13) * 100) / 100 });
  renderControls();
  applyLive();
}

function bind() {
  document.getElementById('appearance').addEventListener('click', (e) => {
    const v = e.target.dataset.v; if (!v) return;
    state.appearance = v;
    document.documentElement.dataset.theme = v === 'dark' ? 'dark' : 'light';
    for (const b of e.currentTarget.children) b.setAttribute('aria-pressed', String(b.dataset.v === v));
    render();
  });
  if (state.appearance === 'dark') document.documentElement.dataset.theme = 'dark';
  for (const b of document.getElementById('appearance').children) b.setAttribute('aria-pressed', String(b.dataset.v === state.appearance));
  const platform = document.getElementById('platform');
  const showPlatform = () => { for (const b of platform.children) b.setAttribute('aria-pressed', String(b.dataset.v === state.platform)); };
  showPlatform();
  platform.addEventListener('click', (e) => {
    const v = e.target.dataset.v; if (!v || e.target.disabled) return;
    state.platform = v;
    const url = new URL(location.href);
    url.hash = ''; url.searchParams.delete('section');
    if (v === 'mac') url.searchParams.delete('platform'); else url.searchParams.set('platform', v);
    history.replaceState(null, '', url);
    showPlatform();
    render();
    scrollTo(0, 0);
  });
  bindPhone(document.getElementById('sections'));
  const rm = document.getElementById('reduce-motion');
  const pa = document.getElementById('play-anyway');
  rm.addEventListener('change', () => document.body.classList.toggle('reduce-motion', rm.checked));
  pa.addEventListener('change', () => document.body.classList.toggle('play-anyway', pa.checked));
  document.getElementById('toggle-controls').addEventListener('click', () => document.getElementById('page').classList.toggle('controls-hidden'));
  document.getElementById('sections').addEventListener('click', (e) => {
    const b = e.target.closest('[data-b]');
    if (b) { state.backdrop = b.dataset.b; render(); return; }
    const redraw = surfaceClick(e);
    if (redraw) { renderSection(redraw); return; }
    const c = e.target.closest('[data-col]');
    if (c) { setColumnWidth(+c.dataset.col); return; }
    if (e.target.id === 'replay') {
      for (const row of document.querySelectorAll('.needs-row')) { row.classList.remove('needs-row'); void row.offsetWidth; row.classList.add('needs-row'); }
    }
  });
  document.getElementById('sections').addEventListener('click', (e) => {
    const replay = e.target.closest('.replay');
    if (replay) play(replay.closest('.live-panel'));
    const hist = e.target.closest('.history-toggle');
    if (hist) toggleHistory(hist);
    if (e.target.closest('#composer-grow')) growComposer(e.target.closest('#composer-grow'));
  });
  // The panel's whole header and the pill toggle on press, not on release:
  // pressing the mouse opens or closes it at once. Replay keeps its own click.
  // Keyboard: the header and the pill are focusable; Enter or Space toggles.
  const sections = document.getElementById('sections');
  sections.addEventListener('pointerdown', (e) => {
    if (e.button !== 0 || e.target.closest('.replay')) return;
    const target = e.target.closest('.activity-slot .live-panel .head, .activity-slot .compact-pill');
    if (!target) return;
    e.preventDefault();
    toggleCompact(target);
  });
  // Aitvaras view: the sidebar's Aitvaras button and the chat rows switch the
  // content view on press (interface motion, spring.snappy).
  // The header counts open their list on press; pressing elsewhere closes it.
  sections.addEventListener('pointerdown', (e) => {
    if (e.button !== 0) return;
    const chip = e.target.closest('.count-chip');
    const view = e.target.closest('.view-aitvaras');
    if (!view) return;
    if (e.target.closest('.ai-popover')) return;
    togglePopover(view, chip ? chip.dataset.pop : null);
  });
  sections.addEventListener('click', (e) => {
    const b = e.target.closest('#ai-demo [data-ai]');
    if (b) { state.aitvarasDemo = b.dataset.ai; render(); }
  });
  sections.addEventListener('pointerdown', (e) => {
    if (e.button !== 0) return;
    const win = e.target.closest('.aitvaras-demo');
    if (!win) return;
    const row = e.target.closest('.aitvaras-row, .chat-row');
    if (!row) return;
    switchView(win, row.classList.contains('aitvaras-row') ? 'aitvaras' : 'chat', row);
  });
  sections.addEventListener('keydown', (e) => {
    if (e.key !== 'Enter' && e.key !== ' ') return;
    const target = e.target.closest?.('.activity-slot .live-panel .head, .activity-slot .compact-pill');
    if (!target || e.target.closest('.replay')) return;
    e.preventDefault();
    toggleCompact(target);
  });
  // Glyph picker: press to choose, type to filter.
  sections.addEventListener('pointerdown', (e) => {
    const cell = e.target.closest('.gp-cell');
    if (!cell) return;
    const pane = cell.closest('.pane');
    pane.querySelectorAll('.gp-cell.on').forEach((c) => c.classList.remove('on'));
    cell.classList.add('on');
    const g = glyphSet.glyphs.find((x) => x.name === cell.dataset.glyph);
    pane.querySelector('.gp-sample-glyph').innerHTML = glyphIcon(g.name);
    pane.querySelector('.gp-sample-name').textContent = `${g.name}: ${g.use}`;
    centerIcons(pane);
  });
  sections.addEventListener('input', (e) => {
    if (!e.target.matches('.gp-search')) return;
    const picker = e.target.closest('.glyph-picker');
    const tokens = e.target.value.trim().toLowerCase().split(/\s+/).filter(Boolean);
    picker.querySelectorAll('.gp-cell').forEach((c) => { c.hidden = !glyphMatches(c.dataset.search, tokens); });
    picker.querySelectorAll('.gp-cat').forEach((cat) => { cat.hidden = ![...cat.querySelectorAll('.gp-cell')].some((c) => !c.hidden); });
  });
  // Working timers tick once a second.
  const t0 = performance.now();
  setInterval(() => {
    for (const el of document.querySelectorAll('.working[data-start]')) {
      const s = Number(el.dataset.start) + Math.floor((performance.now() - t0) / 1000);
      el.querySelector('.w-timer').textContent = `${Math.floor(s / 60)}:${String(s % 60).padStart(2, '0')}`;
    }
  }, 1000);
  const controls = document.getElementById('controls');
  controls.addEventListener('input', onControlInput);
  controls.addEventListener('click', (e) => {
    if (e.target.closest('#edit-mode button')) { state.editMode = e.target.dataset.v; renderControls(); }
    if (e.target.id === 'save') save();
    if (e.target.id === 'reset') { state.edits.clear(); applyLive(); renderControls(); }
  });
  // Chat text size: Cmd +/- /0 like View > Make Text Bigger / Smaller / Actual Size.
  // Appearance switch: one button and ⇧⌘L flip between light and dark. On
  // this page it flips the catalog itself (both panes view becomes the
  // opposite single appearance of the page's current one).
  const flipAppearance = () => {
    const now = document.documentElement.dataset.theme === 'dark' ? 'dark' : 'light';
    document.querySelector(`#appearance [data-v="${now === 'dark' ? 'light' : 'dark'}"]`).click();
  };
  document.addEventListener('click', (e) => { if (e.target.closest('.appearance-toggle')) flipAppearance(); });
  document.addEventListener('keydown', (e) => {
    if ((e.metaKey || e.ctrlKey) && e.shiftKey && e.key.toLowerCase() === 'l') { e.preventDefault(); flipAppearance(); }
  });
  document.addEventListener('keydown', (e) => {
    if (!(e.metaKey || e.ctrlKey)) return;
    const def = parseFloat(state.byKey.get('chat.size').light);
    const min = parseFloat(state.byKey.get('chat.sizeMin').light);
    const max = parseFloat(state.byKey.get('chat.sizeMax').light);
    const now = state.chatSize ?? def;
    let next = null;
    if (e.key === '=' || e.key === '+') next = Math.min(max, now + 1);
    else if (e.key === '-') next = Math.max(min, now - 1);
    else if (e.key === '0') next = def;
    if (next === null) return;
    e.preventDefault();
    state.chatSize = next === def ? null : next;
    applyLive();
  });
}

// A count's list opens under the header (interface motion): it fades in and
// drops 4 pt into place; pressing the same count, or anywhere else, closes it.
function togglePopover(view, name) {
  for (const pop of view.querySelectorAll('.ai-popover')) {
    const open = pop.dataset.pop === name && pop.hidden;
    const chip = view.querySelector(`.count-chip[data-pop="${pop.dataset.pop}"]`);
    if (open) {
      pop.hidden = false;
      chip.setAttribute('aria-expanded', 'true');
      animate(pop, [{ opacity: 0 }, { opacity: 1 }], { duration: 'fast', easing: 'out' });
      animate(pop, [{ transform: 'translateY(-4px)' }, { transform: 'none' }], { spring: 'snappy' });
      window.checkCentering?.();
    } else if (!pop.hidden) {
      chip.setAttribute('aria-expanded', 'false');
      animate(pop, [{ opacity: 1 }, { opacity: 0 }], { duration: 'fast', easing: 'out' }).then(() => { if (chip.getAttribute('aria-expanded') === 'false') pop.hidden = true; });
    }
  }
}

// The old view steps back quickly, the new one fades in and rises 8 pt.
function switchView(win, to, row) {
  if (win.dataset.view === to) return;
  const incoming = win.querySelector(`.view-${to}`);
  const outgoing = win.querySelector(`.view-${win.dataset.view}`);
  win.dataset.view = to;
  win.querySelectorAll('.aitvaras-row, .chat-row').forEach((r) => r.classList.toggle('selected', r === row));
  incoming.hidden = false;
  animate(outgoing, [{ opacity: 1 }, { opacity: 0 }], { duration: 'fast', easing: 'out' }).then(() => { if (win.dataset.view === to) outgoing.hidden = true; });
  animate(incoming, [{ opacity: 0 }, { opacity: 1 }], { duration: 'standard', easing: 'out' });
  animate(incoming, [{ transform: 'translateY(8px)' }, { transform: 'none' }], { spring: 'snappy' });
}

const longDraft = 'Also check the other timing tests in the sync module. Several of them still sleep for a fixed time before asserting, which is the same pattern that made this one flaky.<br><br>For each one: switch it to wait for the event it actually depends on, add a timeout with a clear failure message, and run it 20 times on CI before you call it done.';
async function growComposer(button) {
  const editor = document.querySelector('#composer-anim .editor');
  const expand = button.textContent.trim() === 'Expand';
  const from = editor.getBoundingClientRect().height;
  editor.innerHTML = expand ? longDraft : 'Also check the other timing tests';
  editor.style.height = '';
  const to = editor.getBoundingClientRect().height;
  button.querySelector('.t') ? (button.querySelector('.t').textContent = expand ? 'Collapse' : 'Expand') : (button.textContent = expand ? 'Collapse' : 'Expand');
  await animate(editor, [{ height: `${from}px` }, { height: `${to}px` }], { spring: 'snappy' });
  editor.getAnimations().forEach((a) => a.cancel());
}

// Reference mode renders one app window filling the browser window, for the
// reference screenshots (scripts/references.mjs):
//   ?ref=chat|aitvaras|<a view in surfaces.js>&theme=light|dark
function renderReference(params) {
  const theme = params.get('theme') === 'dark' ? 'dark' : 'light';
  document.documentElement.dataset.theme = theme;
  document.body.classList.add('reference');
  if (params.get('ref') === 'aitvaras') state.aitvarasDemo = 'answer';
  const view = params.get('ref');
  const html = view === 'aitvaras' ? dispatcherWindow() : referenceViews[view]?.() ?? appWindow();
  document.body.innerHTML = `<div id="sections" class="ref-root" data-theme="${theme}">${html}</div>`;
  const root = document.getElementById('sections');
  wrapLabels(root);
  snapWidths(root);
  fitComposers(root);
  centerIcons(document);
  document.body.dataset.ready = String(checkCentering(root).length === 0);
}

async function main() {
  await loadTokens();
  await loadGlyphs();
  useTokens((k) => state.byKey.get(k)?.light);
  const params = new URLSearchParams(location.search);
  if (params.has('ref')) { renderReference(params); return; }
  try { state.writable = (await (await fetch('/api/status')).json()).writable; } catch { state.writable = false; }
  bind();
  render();
  renderControls();
  document.body.classList.toggle('embedded', window.top !== window); // side-by-side.html
}

main();
