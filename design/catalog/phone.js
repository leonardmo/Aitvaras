// The phone app's screens (Android). Spec: design/components/android.md.
// Sample content is fictional.
//
// The Mac's window, folded onto one screen: the sidebar is the back layer
// (the backdrop gradient under the translucent tint), a chat is an opaque
// sheet that slides over it, and the folded sidebar's floating glass bar is
// the dock at the bottom. In a chat the same glass becomes the composer and
// New chat becomes Send. Every movement is a CSS transition on a token
// spring, switched by the data- attributes of .ph-screen.
import { card, command, allow, caution } from './cards.js';
import { panelHtml } from './activity.js';

let d; // the catalog's helpers, set by addPhone

export const phoneGroups = [
  ['Try it', ['phone']],
  ['Screens', ['phone-home', 'phone-chat', 'phone-asks', 'phone-composer', 'phone-sheets', 'phone-pages', 'phone-devices']],
  ['Around the app', ['phone-system', 'phone-rules']],
  ['After the first build', ['phone-aitvaras']],
];

const ic = (name, size = 20, cls = '') => d.icon(name, { size, cls });
const btn = (label, kind = 'secondary', act = '') => `<button class="btn ${kind}" ${act ? `data-ph="${act}"` : ''}>${label}</button>`;
const round = (name, title, act = '', cls = '') => `<button class="ph-round ${cls}" title="${title}" aria-label="${title}" ${act ? `data-ph="${act}"` : ''}>${ic(name)}</button>`;
const glyph = (name, state = null) => `<span class="glyph">${ic(name)}${state ? d.badgeHtml(state, 'sm') : ''}</span>`;
const sw = (on, act = '') => `<button class="ph-switch" role="switch" aria-checked="${on}" ${act ? `data-ph="${act}"` : 'data-ph="toggle"'}><i></i></button>`;
const mark = (px, gray = false) => `<div class="dragon-mark ${gray ? 'is-gray' : ''}" style="width:${px}px;height:${px}px"></div>`;
const tag = (text, name = '', cls = '') => `<span class="s-tag ${cls}">${name ? ic(name, 12) : ''}${text}</span>`;

// ---------- the frame ----------

const statusBar = (light = false) => `<div class="ph-status ${light ? 'on-dark' : ''}"><span class="num">9:41</span><span class="grow"></span>${ic('wifi', 15)}<svg width="24" height="12" viewBox="0 0 24 12" aria-hidden="true"><rect x=".5" y=".5" width="20" height="11" rx="3.5" fill="none" stroke="currentColor" opacity=".45"/><rect x="2" y="2" width="14" height="8" rx="2" fill="currentColor"/><path d="M22 4v4a2 2 0 0 0 0-4z" fill="currentColor" opacity=".45"/></svg></div>`;
const phone = (inner, { caption = '', note = '', attrs = '', status = false, cls = '' } = {}) => `<figure class="ph-fig"><div class="ph-screen ${cls}" ${attrs} style="--backdrop: var(--backdrop-${d.state.backdrop})">
    <div class="ph-back"></div>${inner}${statusBar(status)}<i class="ph-gesture ${status ? 'on-dark' : ''}"></i></div>
    ${caption ? `<figcaption><b>${caption}</b>${note ? `<span>${note}</span>` : ''}</figcaption>` : ''}</figure>`;
const set = (...phones) => d.panes(() => `<div class="ph-set">${phones.map((p) => p()).join('')}</div>`, { single: true });

// ---------- the dock: bar, composer, search ----------

const modes = {
  ask: ['shield', 'Ask', 'Asks before every change'],
  auto: ['sparkle', 'Auto', 'Works alone, asks when it’s risky'],
  full: ['shieldAlert', 'Full access', 'Never asks, for 60 minutes'],
};
const gauges = (five = 64, week = 13, ctx = 35) => `<button class="usage-mini" data-ph="sheet:usage" title="Usage" aria-label="Usage: 5 hours ${five}%, week ${week}%, context ${ctx}%"><span class="${five >= 85 ? 'g-high' : five >= 50 ? 'g-elevated' : 'g-low'}"></span><span class="g-low"></span><span class="ctx" style="--fill:${ctx}%"></span></button>`;
const modeChip = (mode) => `<button class="chip ph-mode ${mode === 'full' ? 'risk' : ''}" data-ph="sheet:settings" title="${modes[mode][1]}" aria-label="${modes[mode][1]}">${ic(modes[mode][0], 17, mode === 'full' ? '' : 'dim')}${mode === 'full' ? '<span class="num">42m</span>' : ''}</button>`;
const tabs = [['chats', 'chat', 'Chats'], ['memory', 'memory', 'Memory'], ['activity', 'activity', 'Activity'], ['settings', 'settings', 'Settings']];

const dock = ({ mode = 'auto', text = '', placeholder = 'Message', waiting = 1, model = 'Opus, Medium', files = '', search = '' } = {}) => `<div class="ph-dock">
    <div class="ph-glass glass">
      <div class="ph-bar"><i class="ph-pick"></i>${tabs.map(([id, name, label]) => `<button class="ph-tab" data-ph="tab:${id}" data-tab="${id}">${ic(name)}${id === 'activity' && waiting ? `<span class="wait-count">${waiting}</span>` : ''}<span>${label}</span></button>`).join('')}</div>
      <div class="ph-comp">
        ${files ? `<div class="ph-files">${files}</div>` : ''}
        <div class="ph-editor" contenteditable="plaintext-only" spellcheck="false" role="textbox" aria-label="${placeholder}" data-placeholder="${placeholder}">${text}</div>
        <div class="ph-tools"><button class="ph-attach" data-ph="sheet:attach" title="Attach" aria-label="Attach">${ic('paperclip')}</button>
          <button class="chip ph-model" data-ph="sheet:settings"><span class="agent-mark">${ic('cloud', 12)}</span>${mode === 'full' ? model.split(',')[0] : model}</button><span class="grow"></span>${gauges()}${modeChip(mode)}</div>
      </div>
      <div class="ph-find"><button class="ph-attach" data-ph="home" title="Close" aria-label="Close">${ic('x')}</button><span class="ph-query">${search || '<span class="ph-ph">Search chats</span>'}</span></div>
    </div>
    <button class="ph-orb" data-ph="orb" aria-label="New chat"><span class="o-new">${ic('compose', 22)}</span><span class="o-send">${ic('arrowUp', 22)}</span><span class="o-stop">${ic('stop', 18)}</span></button>
  </div>`;

const keyboard = () => `<div class="ph-keys" aria-hidden="true">${['qwertyuiop', 'asdfghjkl', 'zxcvbnm'].map((r, i) => `<div>${i === 2 ? '<i class="wide">⇧</i>' : ''}${[...r].map((c) => `<i>${c}</i>`).join('')}${i === 2 ? '<i class="wide">⌫</i>' : ''}</div>`).join('')}<div><i class="wide">?123</i><i>,</i><i class="space"></i><i>.</i><i class="wide">↵</i></div></div>`;

// ---------- the back layer: Chats, Memory, Activity, Settings ----------

const place = (id, title, body, { actions = '', lead = '' } = {}) => `<div class="ph-place" data-place="${id}"><header class="ph-title">${lead}<h1>${title}</h1><span class="grow"></span>${actions}</header>${body}</div>`;

const samples = {
  sync: { title: 'Fix flaky sync test', glyph: 'bug', project: 'Website', device: 'Home server', state: 'running', doing: 'Running the sync test 20 times', time: '0:38' },
  notes: { title: 'Draft release notes', glyph: 'doc', project: 'Website', device: 'Mac', state: 'needs', doing: 'Wants to run a command', time: '2 min' },
  branch: { title: 'Branch cleanup', glyph: 'branch', project: 'Website', device: 'Mac', state: null, doing: 'Mac', time: '2 d' },
  week: { title: 'Plan the week', glyph: 'calendar', project: 'Garden planner', device: 'Home server', state: 'finished', doing: 'Finished on Home server', time: '14 min' },
  chart: { title: 'Usage chart for the dashboard', glyph: 'chart', project: 'Garden planner', device: 'Home server', state: 'failed', doing: 'Failed: the data file is empty', time: '1 h' },
  script: { title: 'Migrate build script', glyph: 'terminal', project: 'Garden planner', device: 'Mac', state: 'stopped', doing: 'Stopped by you', time: '3 h' },
};
const chatRow = (id, { dim = false, doing, time } = {}) => {
  const c = samples[id];
  return `<button class="ph-row ${c.state === 'needs' && !dim ? 'needs-row' : ''} ${dim ? 'is-away' : ''}" data-ph="open:${id}" data-menu="${id}">${glyph(c.glyph, dim ? null : c.state)}<span class="ph-text"><b>${c.title}</b><span>${doing ?? c.doing}</span></span>${dim ? ic('copy', 14, 'dim') : ''}<span class="ph-time num">${time ?? c.time}</span></button>`;
};
const folder = (name, rows, { open = true, state = null, more = false } = {}) => `<section class="ph-folder" data-open="${open}"><div class="ph-folder-head"><button class="ph-fold" data-ph="fold" aria-expanded="${open}">${ic('chevronRight', 18, 'chev')}${ic('folder', 19)}<b>${name}</b></button>${state ? `<span class="agg">${d.badgeHtml(state)}</span>` : ''}<button class="ph-plus" data-ph="new:${name}" title="New chat in ${name}" aria-label="New chat in ${name}">${ic('plus', 19)}</button></div>
    ${rows.length ? `<div class="ph-rows"><div>${rows.join('')}${more ? '<button class="ph-more">Show more</button>' : ''}</div></div>` : ''}</section>`;
const brand = `<span class="ph-brand">${mark(30)}</span>`;
const homeActions = () => round('search', 'Search', 'search');
const chatsPlace = (body) => place('chats', 'Aitvaras', body ?? `
    ${folder('Website', [chatRow('sync'), chatRow('notes'), chatRow('branch')], { more: true })}
    ${folder('Garden planner', [chatRow('week'), chatRow('chart'), chatRow('script')])}
    ${folder('Recipes app', [chatRow('branch', { doing: 'Home server', time: '5 d' })], { open: false, state: 'needs' })}
    ${folder('Travel 2027', [], { open: false })}
    <button class="ph-new-project">${ic('folderPlus', 19)}New project</button>`, { lead: brand, actions: homeActions() });

const setting = (label, hint = '', control = '', { lead = '', cls = '', act = '' } = {}) => `<${act ? 'button' : 'div'} class="setting ${cls}" ${act ? `data-ph="${act}"` : ''}>${lead}<span class="text">${label}${hint ? `<span class="hint">${hint}</span>` : ''}</span>${control}</${act ? 'button' : 'div'}>`;
const group = (title, ...rows) => `${title ? `<div class="group-title">${title}</div>` : ''}<div class="group">${rows.join('')}</div>`;
const tile = (name, state = null) => `<span class="svc-icon">${ic(name, 19)}${state ? d.badgeHtml(state) : ''}</span>`;
const next = (text = '') => `<span class="ph-next">${text}${ic('chevronRight', 17)}</span>`;

const memoryPlace = () => place('memory', 'Memory', `
    <div class="ph-chips"><button class="chip">${ic('folder', 15, 'dim')}Everywhere</button><button class="chip">In use</button><button class="chip">All kinds</button></div>
    ${group('Recent changes', setting('“The trip starts on May 3”', 'Moved to trash in Plan the week, 2 h ago', btn('Undo', 'plain')))}
    ${group('Always known', setting('Prefers short answers with the result first', 'From Plan the week, 2 days ago'))}
    ${group('Memories', setting('The tomatoes are sown in the first week of April', `<span class="ph-tags">${tag('Garden planner', 'folder')}yesterday</span>`), setting('Tests for the site run with npm test', `<span class="ph-tags">${tag('Website', 'folder')}last week</span>`), setting('Is allergic to peanuts', `<span class="ph-tags">${tag('Local models only', 'lock')}last month</span>`))}`,
{ actions: round('search', 'Search memory') + round('plus', 'Add') });

const actRow = (name, tone, title, sub, time) => `<div class="setting ph-act"><span class="s-tile ${tone}">${ic(name, 14)}</span><span class="text">${title}<span class="hint">${sub}</span></span><span class="ph-time num">${time}</span></div>`;
const activityPlace = () => place('activity', 'Activity', `
    <div class="group-title">Waiting for you</div>
    ${card('terminal', 'Run a command', command('npm run build &amp;&amp; npm test'), btn('Deny', 'secondary', 'answer:Denied: npm run build && npm test') + btn('Allow once', 'primary', 'answer:Allowed: npm run build &amp;&amp; npm test'), { sub: 'Website, Draft release notes' })}
    ${group('Today', actRow('check', 'ok', 'Ran 14 commands', 'Fix flaky sync test, without asking', '14:32'), actRow('check', 'ok', 'Commit 3 files', 'Fix flaky sync test, you allowed it once', '14:10'), actRow('x', '', 'Push to origin', 'Fix flaky sync test, you denied it', '13:58'), actRow('exclamation', 'bad', 'Add 3 calendar events', 'Plan the week, the server didn’t answer', '11:05'))}
    ${group('Yesterday', actRow('check', 'ok', 'Moved a chat to Home server', 'Draft release notes', '18:20'))}`,
{ actions: round('search', 'Search activity') });

const settingsPlace = () => place('settings', 'Settings', `
    ${group('Devices', setting('Home server', 'Online, 2 chats running', next(), { lead: tile('server', 'finished') }), setting('Mac', 'Online', next(), { lead: tile('laptop', 'finished') }), setting('This phone', 'Notifications, appearance', next(), { lead: tile('phone') }), setting('Add device', '', next(), { lead: tile('plus') }))}
    ${group('All devices', setting('Chats', 'Opus, Medium, Auto', next(), { lead: tile('chat') }), setting('Permissions', '3 allowed for good', next(), { lead: tile('shield') }), setting('MCP servers', '2 on', next(), { lead: tile('sparkle') }))}
    <div class="group-title">Backdrop</div><div class="group"><div class="setting"><div class="presets">${['dusk', 'ember', 'sea', 'moss', 'graphite'].map((b) => `<button class="p ${b === d.state.backdrop ? 'on' : ''}" data-b="${b}" title="${b}" aria-label="${b}" style="background:linear-gradient(135deg, var(--backdrop-${b}))"></button>`).join('')}</div></div></div>`);

// ---------- the front layer: a chat ----------

const user = (text) => `<div class="user-msg"><div>${text}</div></div>`;
const working = (doing, secs) => `<button class="working" data-start="${secs}"><span class="spin-dot"></span><span class="w-doing">${doing}</span><span class="w-timer">0:${String(secs).padStart(2, '0')}</span></button>`;
const finished = (text, time) => `<button class="working is-done"><span class="spin-dot"></span><span class="w-doing">${text}</span><span class="w-timer">${time}</span></button>`;
const resolved = (text, name = 'check') => `<div class="ph-resolved">${ic(name, 15)}<span>${text}</span></div>`;
const answer = `<p>The test waits a fixed 200 ms before it checks the merged log. On slow runners the merge takes longer, so the check runs too early.</p>
  <h3>What I changed</h3><ul><li>The test waits for the <code>merged</code> event.</li><li>After 5 s it fails with a clear message.</li></ul>
  <pre>await sync.until(.merged,
  timeout: .seconds(5))</pre>`;

const askRun = card('terminal', 'Run a command', command('npm run build &amp;&amp; npm test'), `<button class="btn plain lead" data-ph="answer:Always allowed in Website">Always allow in Website</button>${btn('Deny', 'secondary', 'answer:Denied: npm run build && npm test')}${btn('Allow once', 'primary', 'answer:Allowed: npm run build && npm test')}`, { sub: 'Build the site and run its tests' });

const bodies = {
  sync: () => `${user('Can you find out why the sync test fails on CI only?')}${finished('Read 6 files, edited 2', '1:12')}${answer}${user('Run it 20 times to be sure.')}${working('Running the sync test 20 times', 38)}`,
  notes: () => `${user('Draft the release notes for 0.2 and check that the site still builds.')}${finished('Read 11 files', '0:41')}<p>The notes are in <code>CHANGELOG.md</code>. I’d like to build the site before I call it done.</p>${askRun}`,
  week: () => `${user('Plan my week around the garden work.')}${finished('Read the calendar', '0:09')}<p>The two dry days are Wednesday and Friday, so sowing goes there and the indoor work fills Monday.</p><table><tr><th>Day</th><th>Garden</th></tr><tr><td>Mon</td><td>Sort seeds, 30 min</td></tr><tr><td>Wed</td><td>Sow tomatoes, 1 h</td></tr><tr><td>Fri</td><td>Prepare beds, 2 h</td></tr></table>`,
};
const head = (c, { sub, risk = false } = {}) => `<header class="ph-head">${round('chevronLeft', 'Back', 'back', 'glass')}<button class="ph-name" data-ph="sheet:menu">${glyph(c.glyph, c.state)}<span class="ph-text"><b>${c.title}</b><span>${sub ?? `${c.project}, ${c.device}`}</span></span></button>${round('search', 'Find in chat', '', 'glass')}${risk ? `<div class="ph-risk"><span class="chip risk">${ic('shieldAlert', 14)}Outside the sandbox</span></div>` : ''}</header>`;
const chatLayer = (c, body, opts = {}) => `<div class="ph-chat">${head(c, opts)}<div class="ph-scroll"><div class="column">${body}</div></div>${opts.below ?? ''}</div>`;
const newChat = (project = 'Website') => `<div class="ph-chat"><header class="ph-head">${round('chevronLeft', 'Back', 'back', 'glass')}<div class="ph-name"><span class="ph-text"><b>New chat</b></span></div></header>
    <div class="ph-start">${mark(64)}<h2>What should we do?</h2><div class="ph-chips"><button class="chip">${ic('folder', 15, 'dim')}${project}${ic('chevronsUpDown', 13, 'dim')}</button><button class="chip" data-ph="sheet:settings">${ic('server', 15, 'dim')}Home server${ic('chevronsUpDown', 13, 'dim')}</button></div></div></div>`;

// A drawing of a QR code, not a real one: finder squares and a fixed pattern.
const qrSample = () => {
  const n = 25; let path = ''; let seed = 7;
  const finder = (x, y) => (x < 8 && y < 8) || (x >= n - 8 && y < 8) || (x < 8 && y >= n - 8);
  for (let y = 0; y < n; y += 1) for (let x = 0; x < n; x += 1) { seed = (seed * 1103515245 + 12345) % 2147483648; if (!finder(x, y) && (seed >> 16) % 2) path += `M${x} ${y}h1v1h-1z`; }
  const eye = (x, y) => `<path d="M${x} ${y}h7v7h-7z"/><path fill="var(--palette-neutral-0)" d="M${x + 1} ${y + 1}h5v5h-5z"/><path d="M${x + 2} ${y + 2}h3v3h-3z"/>`;
  return `<svg width="240" height="240" viewBox="0 0 240 240" aria-hidden="true"><path fill="none" stroke="currentColor" stroke-width="4" stroke-linecap="round" d="M2 58V30A28 28 0 0 1 30 2H58M182 2h28a28 28 0 0 1 28 28v28M238 182v28a28 28 0 0 1-28 28h-28M58 238H30A28 28 0 0 1 2 210v-28"/>
    <g transform="translate(32 32)"><rect width="176" height="176" rx="14" fill="var(--palette-neutral-0)"/><g transform="translate(13 13) scale(6)" fill="var(--palette-neutral-ink)" shape-rendering="crispEdges"><path d="${path}"/>${eye(0, 0)}${eye(18, 0)}${eye(0, 18)}</g></g></svg>`;
};

// ---------- sheets ----------

const sheet = (inner, title = '') => `<div class="ph-scrim" data-ph="close"></div><div class="ph-sheet" role="dialog" aria-label="${title}"><i class="ph-grip"></i>${inner}</div>`;
const pick = (options, on, act) => `<div class="ph-seg" style="--n:${options.length};--at:${on}"><i></i>${options.map((o, i) => `<button aria-pressed="${i === on}" data-ph="${act}:${i}">${o}</button>`).join('')}</div>`;
const modeTile = (id, on) => `<button class="ask-option ${on ? 'on' : ''} ${id === 'full' ? 'is-risk' : ''}" data-ph="mode:${id}" role="radio" aria-checked="${on}"><span class="ph-mode-icon">${ic(modes[id][0], 19)}</span><span class="grow"><b>${modes[id][1]}</b><span>${modes[id][2]}</span></span>${on ? ic('check', 18) : ''}</button>`;
const sheets = {
  settings: (mode = 'auto') => sheet(`
    <div class="group-title">Device</div>${pick([`${ic('server', 16)}Home server`, `${ic('laptop', 16)}Mac`], 0, 'seg')}
    <div class="group-title">Model</div>${pick(['Claude Code', 'Codex'], 0, 'seg')}
    <div class="ph-models">${[['Opus', 'Strongest'], ['Sonnet', 'Faster'], ['Haiku', 'Quick tasks']].map(([m, hint], i) => `<button class="ask-option ${i === 0 ? 'on' : ''}" data-ph="model:${m}"><span><b>${m}</b><span>${hint}</span></span></button>`).join('')}</div>
    <div class="ph-effort"><span>Effort</span>${pick(['Low', 'Medium', 'High', 'Max'], 1, 'effort')}</div>
    <div class="group-title">Permissions</div><div class="ask-options" role="radiogroup">${Object.keys(modes).map((m) => modeTile(m, m === mode)).join('')}</div>
    ${mode === 'full' ? `<div class="ph-ends"><span>Ends in <b class="num">42 min</b></span>${btn('Add an Hour')}</div>` : ''}`, 'Chat settings'),
  usage: () => sheet(`<h2>Claude usage</h2>${[['5 hours', 64, 'g-elevated', 'Resets at 16:00', 40, 'At this pace the limit is reached at about 14:05'], ['Week', 13, 'g-low', 'Resets on Monday at 9:00', 43, '']].map(([what, pct, g, when, passed, pace]) => `<div class="ph-limit"><div><b>${what}</b><b class="num">${pct}%</b></div><div class="ph-meter"><i class="${g}" style="width:${pct}%"></i><i class="tick" style="left:${passed}%"></i></div><span>${pace ? `<em>${pace}.</em> ` : ''}${when}</span></div>`).join('')}
    <div class="ph-limit"><div><b>Context</b><b class="num">35%</b></div><div class="ph-meter"><i class="ph-ctx" style="width:35%"></i></div><span>How full this chat is</span></div>${btn('Compact Now')}`, 'Usage'),
  attach: () => sheet(`<div class="ph-actions3">${[['image', 'Photos'], ['camera', 'Camera'], ['doc', 'Files']].map(([i, l]) => `<button data-ph="close"><span>${ic(i, 24)}</span>${l}</button>`).join('')}</div>`, 'Attach'),
  menu: (id = 'notes') => sheet(`<div class="ph-menu-head">${glyph((samples[id] ?? samples.notes).glyph, (samples[id] ?? samples.notes).state)}<span class="ph-text"><b>${(samples[id] ?? samples.notes).title}</b><span>${(samples[id] ?? samples.notes).project}, ${(samples[id] ?? samples.notes).device}</span></span></div>
    <div class="ph-menu">${[['pencil', 'Rename'], ['sparkle', 'Choose glyph'], ['moveTo', 'Move to…'], ['archive', 'Archive'], ['trash', 'Delete…']].map(([i, l]) => `<button data-ph="close" class="${i === 'trash' ? 'danger' : ''}">${ic(i, 20)}${l}</button>`).join('')}</div>`, 'Chat'),
};

// ---------- static screens built from the layers ----------

const home = (opts = {}, attrs = '') => phone(`${chatsPlace(opts.body)}${dock({ waiting: opts.waiting ?? 1, ...opts.dock })}${opts.sheet ?? ''}`, { ...opts, attrs: `data-view="home" data-place="chats" ${opts.sheet ? 'data-sheet' : ''} ${attrs}` });
const onPlace = (id, render, opts) => phone(render() + dock(), { ...opts, attrs: `data-view="home" data-place="${id}"` });
const chat = (c, body, { dockOpts = {}, attrs = '', sheetHtml = '', keys = false, ...opts } = {}) => phone(`${chatLayer(c, body, opts)}${opts.replace ?? dock(dockOpts)}${keys ? keyboard() : ''}${sheetHtml}`, { ...opts, attrs: `data-view="chat" data-place="chats" ${dockOpts.text ? 'data-text' : ''} ${sheetHtml ? 'data-sheet' : ''} ${keys ? 'data-keys data-compose' : ''} ${attrs}` });
const page = (title, hero, body, opts) => phone(`<div class="ph-place ph-page" data-place="chats"><header class="ph-head">${round('chevronLeft', 'Back', '', 'glass')}<div class="ph-name"><span class="ph-text"><b>${title}</b></span></div></header>${hero}${body}</div>`, { ...opts, attrs: 'data-view="home" data-place="chats"' });
const welcome = (inner, opts) => phone(`<div class="ph-welcome">${inner}</div>`, { ...opts, attrs: 'data-view="home"' });

export function addPhone(helpers) {
  d = helpers;
  const { section } = d;

  section('phone', 'The app', 'This one works: open a chat, go back or swipe from the left edge, change the place in the bar, hold a chat for its menu, type and send, answer the card, open the settings from the composer. The Mac’s sidebar is the back layer, a chat is a sheet over it, and one piece of glass is the bar, the composer and the search field.', () => `
    <div class="row" style="margin-bottom:14px"><span class="label">Backdrop</span><div class="presets">${['dusk', 'ember', 'sea', 'moss', 'graphite'].map((b) => `<button class="p ${d.state.backdrop === b ? 'on' : ''}" data-b="${b}" title="${b}" style="background:linear-gradient(135deg, var(--backdrop-${b}))"></button>`).join('')}</div></div>
    ${d.panes(() => `<div class="ph-set">${phone(`${chatsPlace()}${memoryPlace()}${activityPlace()}${settingsPlace()}<div class="ph-front"></div>${dock()}<div class="ph-sheets"></div>`, { cls: 'is-live', attrs: 'data-view="home" data-place="chats"' })}</div>`)}`);

  section('phone-home', 'Chats', 'The sidebar as the first screen. A row says what the chat is doing, so most of the time you don’t need to open it.', () => set(
    () => home({ caption: 'Chats', note: 'States, colors and the amber row are the sidebar’s' }),
    () => home({ caption: 'A device is away', note: 'Its chats stay readable as copies, and dim', waiting: 0, body: `<button class="ph-notice">${ic('cloud', 18)}<span>Mac is offline since 8:15</span></button>${folder('Website', [chatRow('sync'), chatRow('notes', { dim: true, doing: 'Copy from Mac', time: '2 h' }), chatRow('branch', { dim: true, doing: 'Copy from Mac' })])}${folder('Garden planner', [chatRow('week'), chatRow('script', { dim: true, doing: 'Copy from Mac', time: '5 h' })])}` }),
    () => phone(`<div class="ph-place" data-place="chats"><div class="ph-hits"><div class="group-title">Chats</div>${chatRow('sync')}<div class="group-title">Messages</div>${[['bug', 'Fix flaky sync test', 'On slow runners the <mark>merge</mark> takes longer, so…', '14:02'], ['branch', 'Branch cleanup', 'Delete the branches that are <mark>merge</mark>d into main?', 'Sun'], ['terminal', 'Migrate build script', '…waits for the <mark>merge</mark> queue before it…', 'Dec 12']].map(([g, t, x, w]) => `<button class="ph-row">${glyph(g)}<span class="ph-text"><b>${t}</b><span>${x}</span></span><span class="ph-time num">${w}</span></button>`).join('')}</div></div>${dock({ search: 'merge<i class="ph-caret"></i>' })}${keyboard()}`, { caption: 'Search', note: 'The bar becomes the field, at your thumb', attrs: 'data-view="find" data-place="chats" data-keys' }),
    () => home({ caption: 'No chats yet', waiting: 0, body: `<div class="ph-empty">${mark(88)}<h2>No chats yet</h2><p>Start one here or on your Mac. It shows up on both.</p></div>` })));

  section('phone-chat', 'Chat', 'The text gets the whole width and no lines or bars around it: it fades out under the header and runs beneath the glass.', () => set(
    () => chat(samples.sync, bodies.sync(), { caption: 'Answer and a running turn', attrs: 'data-running' }),
    () => chat(samples.sync, `${user('Can you find out why the sync test fails on CI only?')}${panelHtml()}<div class="after-panel"></div>`, { caption: 'The activity panel', note: 'Opens in place from the working pill', attrs: 'data-running' }),
    () => chat({ ...samples.sync, state: 'running' }, `${user('Upgrade the packages and get the tests green.')}${working('Installing 214 packages', 52)}`, { caption: 'Full access', note: 'The minutes left stay in view', risk: true, dockOpts: { mode: 'full' }, attrs: 'data-running' }),
    () => chat({ ...samples.week, state: null }, bodies.week().replace('Plan my week around the garden work.', 'And the plan for this week?'), { caption: 'Going back', note: 'The sheet follows your finger, and the composer turns back into the bar', cls: 'is-peek' }).replace('data-view="chat"', 'data-view="home"').replace('<div class="ph-chat">', `${chatsPlace()}<div class="ph-chat">`)));

  section('phone-asks', 'When a chat needs you', 'The cards of the Mac at touch size. The answer sits at the bottom of the card, the main one at the right, where the thumb is.', () => set(
    () => chat(samples.notes, bodies.notes(), { caption: 'Approval' }),
    () => chat(samples.notes, `${user('Clean up and publish the branch.')}${card('terminal', 'Run a command', command('rm -rf target &amp;&amp; git push <span class="ph-nb">--force</span>', ['Deletes files', 'Rewrites git history']), allow(false), { tone: 'risk', sub: 'Clean up and publish the branch' })}`, { caption: 'Risky approval', note: 'Says what makes it risky, on the command itself' }),
    () => chat(samples.sync, `${user('Make the test wait longer.')}${card('question', 'Which timeout should the test use?', `<div class="ask-options" role="radiogroup"><button class="ask-option on" data-ph="option"><i class="ask-radio"></i><span><b>5 seconds</b><span>Fails fast on CI</span></span></button><button class="ask-option" data-ph="option"><i class="ask-radio"></i><span><b>30 seconds</b><span>Tolerates slow runners</span></span></button><label class="ask-option own">${ic('pencil', 18)}<input placeholder="Something else…" aria-label="Your own answer"></label></div>`, btn('Answer', 'primary'))}`, { caption: 'Question' }),
    () => chat(samples.sync, `${user('Plan it first.')}${card('plan', 'Plan', '<ul class="steps"><li class="pending"><span class="mark"></span>Replace the fixed wait with the merged event</li><li class="pending"><span class="mark"></span>Add a 5 s timeout with a clear message</li><li class="pending"><span class="mark"></span>Run the test 20 times on CI</li></ul>', btn('Keep planning') + btn('Approve plan', 'primary'), { sub: '3 steps' })}${resolved('Allowed: npm test')}${resolved('Answered on Mac')}`, { caption: 'Plan, and decided cards', note: 'A decided card becomes one quiet line' })));

  const fileChip = (name, sub, iconName) => `<span class="ph-file">${ic(iconName, 18)}<span><b>${name}</b><span>${sub}</span></span><button aria-label="Remove">${ic('x', 14)}</button></span>`;
  section('phone-composer', 'New chat and composer', 'One line until you type. Then it grows upward with the model, and Send turns Dusk. In a running chat Send becomes Stop.', () => set(
    () => phone(newChat() + dock({ placeholder: 'First message' }), { caption: 'New chat', note: 'Starts with your last choices', attrs: 'data-view="chat" data-place="chats"' }),
    () => chat({ ...samples.week, state: null }, bodies.week(), { caption: 'Typing', keys: true, dockOpts: { text: 'Move the sowing to Thursday, and' } }),
    () => chat({ ...samples.week, state: null }, bodies.week(), { caption: 'With files', attrs: 'data-compose data-files', dockOpts: { text: 'Does this plan fit?', files: fileChip('Garden.jpg', 'JPEG, 1.4 MB', 'image') + fileChip('beds.pdf', 'PDF, 2.1 MB', 'doc') } }),
    () => chat({ ...samples.notes, state: null }, `${user('Draft the release notes for 0.2.')}${finished('Read 11 files', '0:41')}<p>The notes are in <code>CHANGELOG.md</code>.</p>`, { caption: 'A copy', note: 'Its device is away; one line takes the composer’s place', replace: `<div class="ph-replace glass">${ic('copy', 18)}<span>A copy. Mac is offline.</span></div>` })));

  section('phone-sheets', 'Sheets', 'One level: everything about a chat’s settings is on one sheet, nothing opens another. A swipe down or a tap outside closes it.', () => set(
    () => chat({ ...samples.week, state: null }, bodies.week(), { caption: 'Chat settings', note: 'Device, model, effort and permissions at once', sheetHtml: sheets.settings() }),
    () => chat({ ...samples.week, state: null }, bodies.week(), { caption: 'In Full access', risk: true, dockOpts: { mode: 'full' }, sheetHtml: sheets.settings('full') }),
    () => chat({ ...samples.week, state: null }, bodies.week(), { caption: 'Usage', note: 'The tick is how much of the time has passed', sheetHtml: sheets.usage() }),
    () => home({ caption: 'Hold a chat', sheet: sheets.menu('notes') }),
    () => chat({ ...samples.week, state: null }, bodies.week(), { caption: 'Attach', sheetHtml: sheets.attach() })));

  section('phone-pages', 'Memory, Activity, Settings', 'The other places lie on the same backdrop, with their rows on glass groups.', () => set(
    () => onPlace('memory', memoryPlace, { caption: 'Memory' }),
    () => onPlace('activity', activityPlace, { caption: 'Activity', note: 'What waits for you comes first; its title opens the chat' }),
    () => onPlace('settings', settingsPlace, { caption: 'Settings', note: 'Devices first: they’re what you check on a phone' }),
    () => page('Garden planner', '', `${group('Instructions', setting('Short answers. Metric units. The garden is in zone 7b.', '', next()))}
      ${group('Folders', setting('Home server', '~/projects/garden', next(), { lead: tile('server') }), setting('Mac', 'No folder yet', btn('Choose…'), { lead: tile('laptop') }))}
      ${group('New chats', setting('Model', '', next('Opus, Medium')), setting('Permissions', '', next('Auto')))}
      ${group('', setting('Archived chats', '', next('4')))}`, { caption: 'Project' })));

  section('phone-devices', 'Devices and pairing', 'The first start is the dragon and one decision. A device’s page starts with how it is doing.', () => set(
    () => welcome(`<div class="ph-hero">${mark(132)}<h1>Aitvaras</h1><p>Your agents run on your Mac or server. Pair this phone to follow them, answer them and start new work.</p></div><div class="ph-foot">${btn(`${ic('qrCode', 20)}Scan Code`, 'primary')}${btn('Paste Link', 'plain')}</div>`, { caption: 'First start' }),
    () => phone(`<div class="ph-camera"><div class="ph-target">${qrSample()}</div><p>On your Mac: Settings, Add device</p></div><header class="ph-head on-dark">${round('x', 'Close', '', 'glass')}</header>`, { caption: 'Scan', status: true, attrs: 'data-view="home"' }),
    () => welcome(`<div class="ph-hero"><span class="ph-ring still"><span class="svc-icon">${ic('fingerprint', 38)}</span></span><h2>Pair with Home server?</h2><p>Android asks for your fingerprint, face or PIN, so only you can pair this phone.</p></div><div class="ph-foot">${btn('Continue', 'primary')}${btn('Cancel', 'plain')}</div>`, { caption: 'Your check, each time' }),
    () => welcome(`<div class="ph-hero"><span class="ph-ring"><span class="svc-icon">${ic('server', 34)}</span></span><h2>Say yes on Home server</h2><p>Check that it shows the same code.</p><div class="ph-pin num">${[...'4719'].map((n) => `<b>${n}</b>`).join('')}</div></div><div class="ph-foot">${btn('Stop Waiting', 'secondary')}</div>`, { caption: 'Waiting for the OK' }),
    () => page('Home server', `<div class="ph-device">${tile('server', 'finished')}<b>Online</b><span>2 chats running, version 0.1.0</span></div>`, `${group('Agents', setting('Claude Code', 'Signed in', '', { lead: tile('cloud') }), setting('Codex', 'Not signed in', btn('Sign In…'), { lead: tile('cloud') }))}
      ${group('May use Home server', setting('This phone', 'Run chats, change settings, answer', sw(true)), setting('Mac', 'Sync and copies only', sw(false)))}
      ${group('Updates', setting('Update on its own', 'When no chat is running', sw(true)))}
      <button class="btn destructive ph-unpair">Unpair…</button>`, { caption: 'A device' })));

  const note = (title, text, when, cls = '') => `<div class="ph-note glass ${cls}"><span class="s-app"><span class="dragon-mark" style="width:20px;height:20px"></span></span><span class="ph-text"><b>${title}</b><span>${text}</span></span><span class="ph-time num">${when}</span></div>`;
  section('phone-system', 'Notifications', 'They say which chat and what it wants, and open the card. There is no Allow button: you decide where you can see everything it covers.', () => set(
    () => phone(`<div class="ph-lock"><div class="ph-clock num">9:41</div><p>Tuesday, December 22</p>${note('Aitvaras', 'News from your devices', 'now')}</div>`, { caption: 'Lock screen', note: 'Hides the text until you unlock', cls: 'is-wall', status: true }),
    () => phone(`<div class="ph-lock is-shade">${note('Draft release notes', 'Wants to run npm run build', 'now', 'is-needs')}${note('Plan the week', 'Finished', '14 min')}${note('Usage chart for the dashboard', 'Failed: the data file is empty', '1 h')}</div>`, { caption: 'Unlocked', cls: 'is-wall', status: true })));

  section('phone-rules', 'Big text and no blur', 'At 200% text everything wraps and nothing is cut off; the bar keeps its icons. Where Android can’t blur (battery saver), glass becomes a solid surface of the same shape.', () => set(
    () => home({ caption: 'Text at 200%', cls: 'is-big', body: `${folder('Website', [chatRow('sync'), chatRow('notes')])}` }),
    () => chat(samples.notes, askRun, { caption: 'Card at 200%', cls: 'is-big' }),
    () => chat(samples.sync, bodies.sync(), { caption: 'Without blur', cls: 'is-solid', attrs: 'data-running' })));

  const counts = `<button class="count-chip"><span class="needs-dot"></span>2</button><button class="count-chip">${ic('inbox', 14)}1</button>`;
  const aiChat = (body, opts) => phone(`<div class="ph-chat is-ai"><header class="ph-head">${round('sidebar', 'Projects and chats', '', 'glass')}<div class="ph-name"><span class="dragon-mark" style="width:24px;height:24px"></span><span class="ph-text"><b>Aitvaras</b><span>All projects</span></span></div>${counts}</header>${body}</div>${dock({ placeholder: 'Ask Aitvaras' })}`, { ...opts, attrs: 'data-view="chat" data-place="chats"' });
  section('phone-aitvaras', 'Aitvaras as the start screen', 'Once the Aitvaras chat exists, the app opens here, ready to type. Projects and chats are the layer beneath: a tap at the top left or a swipe to the right.', () => set(
    () => aiChat(`<div class="ph-start">${mark(96)}<h2>What’s on your mind?</h2></div>`, { caption: 'Start screen' }),
    () => aiChat(`<div class="ph-scroll"><div class="column">${user('What needs me right now?')}<p>Two approvals are waiting. The first one is small:</p>${card('terminal', 'Run a command', command('npm run build &amp;&amp; npm test'), btn('Deny') + btn('Approve', 'primary'), { sub: 'Website, Draft release notes' })}<p>The other one adds 3 events to your Garden calendar.</p></div></div>`, { caption: 'Cards only inside an answer' })));
}

// ---------- the live phone ----------

const open = (screen, html, view = 'chat') => {
  const front = screen.querySelector('.ph-front');
  front.innerHTML = html;
  d.polish(front);
  void front.offsetWidth; // start from off screen
  screen.dataset.view = view;
};
const closeSheet = (screen) => { delete screen.dataset.sheet; };
const openSheet = (screen, name, arg) => {
  const box = screen.querySelector('.ph-sheets');
  box.innerHTML = sheets[name](arg);
  d.polish(box);
  void box.offsetWidth;
  screen.dataset.sheet = name;
};
const blur = (screen) => { delete screen.dataset.compose; screen.querySelector('.ph-editor').blur(); };
const typed = (screen) => {
  const text = screen.querySelector('.ph-editor').textContent.trim();
  screen.toggleAttribute('data-text', !!text);
  return text;
};
const scrollDown = (screen) => { const s = screen.querySelector('.ph-front .ph-scroll'); if (s) s.scrollTo({ top: s.scrollHeight }); };

function send(screen) {
  const text = typed(screen);
  if (!text) return;
  const editor = screen.querySelector('.ph-editor');
  if (screen.querySelector('.ph-front .ph-start')) {
    open(screen, chatLayer({ title: text.length > 34 ? `${text.slice(0, 32)}…` : text, glyph: 'chat', project: 'Website', device: 'Home server', state: 'running' }, ''));
  }
  const bubble = document.createElement('div');
  bubble.className = 'user-msg';
  bubble.append(Object.assign(document.createElement('div'), { textContent: text }));
  const column = screen.querySelector('.ph-front .column');
  column.append(bubble);
  column.insertAdjacentHTML('beforeend', '<div class="ph-reply"><span class="working"><span class="spin-dot"></span><span class="w-doing">Reading the project</span><span class="w-timer">0:01</span></span></div>');
  editor.textContent = '';
  typed(screen); blur(screen);
  screen.toggleAttribute('data-running', true);
  scrollDown(screen);
  const reply = column.lastElementChild;
  setTimeout(() => { if (reply.isConnected && screen.hasAttribute('data-running')) finish(screen, reply, `${finished('Read 3 files', '0:04')}<p>Done. This is a sample answer, so nothing was changed.</p>`); }, 3600);
}
function finish(screen, reply, html) {
  reply.innerHTML = html;
  d.polish(reply);
  screen.removeAttribute('data-running');
  scrollDown(screen);
}

const actions = {
  tab: (screen, id) => { screen.dataset.place = id; },
  open: (screen, id) => {
    const c = samples[id];
    const body = bodies[id]?.() ?? `${user('Can you take care of this?')}<p>${c.doing}.</p>`;
    screen.toggleAttribute('data-running', c.state === 'running');
    open(screen, chatLayer(c, body));
    scrollDown(screen);
  },
  new: (screen, project) => { screen.removeAttribute('data-running'); open(screen, newChat(project || 'Website')); },
  back: (screen) => { blur(screen); screen.dataset.view = 'home'; },
  home: (screen) => { screen.dataset.view = 'home'; },
  search: (screen) => { screen.dataset.view = 'find'; },
  orb: (screen) => {
    if (screen.dataset.view === 'home') actions.new(screen);
    else if (typed(screen)) send(screen);
    else if (screen.hasAttribute('data-running')) {
      const pill = [...screen.querySelectorAll('.ph-front .working:not(.is-done)')].pop();
      if (pill) finish(screen, pill.closest('.ph-reply') ?? pill.parentElement.appendChild(Object.assign(document.createElement('div'), { className: 'ph-reply' })), resolved('Stopped', 'pause'));
      pill?.remove();
    }
  },
  sheet: (screen, name) => openSheet(screen, name, name === 'settings' ? screen.dataset.mode ?? 'auto' : undefined),
  close: closeSheet,
  fold: (screen, _, el) => {
    const f = el.closest('.ph-folder');
    f.dataset.open = String(f.dataset.open !== 'true');
    el.setAttribute('aria-expanded', f.dataset.open);
  },
  answer: (screen, text, el) => {
    const c = el.closest('.card');
    const line = document.createElement('div');
    line.innerHTML = resolved('', text.startsWith('Denied') ? 'x' : 'check');
    line.querySelector('.ph-resolved span').textContent = text;
    c.replaceWith(line.firstElementChild);
    for (const x of screen.querySelectorAll('.ph-tab .wait-count')) x.remove();
  },
  toggle: (screen, _, el) => el.setAttribute('aria-checked', String(el.getAttribute('aria-checked') !== 'true')),
  option: (screen, _, el) => { for (const o of el.parentElement.querySelectorAll('.ask-option')) o.classList.toggle('on', o === el); },
  seg: (screen, i, el) => {
    el.parentElement.style.setProperty('--at', i);
    for (const b of el.parentElement.querySelectorAll('button')) b.setAttribute('aria-pressed', String(b === el));
  },
  effort: (screen, i, el) => actions.seg(screen, i, el),
  model: (screen, name, el) => { actions.option(screen, name, el); screen.querySelector('.ph-model .t').textContent = screen.dataset.mode === 'full' ? name : `${name}, Medium`; },
  mode: (screen, id) => {
    screen.dataset.mode = id;
    const chip = screen.querySelector('.ph-mode');
    chip.outerHTML = modeChip(id);
    const model = screen.querySelector('.ph-model .t');
    model.textContent = id === 'full' ? model.textContent.split(',')[0] : `${model.textContent.split(',')[0]}, Medium`;
    const box = screen.querySelector('.ph-sheets');
    box.innerHTML = sheets.settings(id);
    d.polish(screen);
  },
};

export function bindPhone(root) {
  let hold = null; let held = false; let drag = null;
  root.addEventListener('click', (e) => {
    const el = e.target.closest('[data-ph]');
    const screen = e.target.closest('.ph-screen.is-live');
    if (!screen) return;
    if (held) { held = false; return; }
    if (el) {
      const [name, ...rest] = el.dataset.ph.split(':');
      actions[name]?.(screen, rest.join(':'), el);
    } else if (e.target.closest('.ph-place .ask-title')) actions.open(screen, 'notes');
    else if (e.target.closest('.ph-chat')) blur(screen);
  });
  root.addEventListener('focusin', (e) => {
    if (e.target.matches('.is-live .ph-editor')) e.target.closest('.ph-screen').toggleAttribute('data-compose', true);
  });
  root.addEventListener('input', (e) => { if (e.target.matches('.is-live .ph-editor')) typed(e.target.closest('.ph-screen')); });
  root.addEventListener('pointerdown', (e) => {
    const screen = e.target.closest('.ph-screen.is-live');
    if (!screen) return;
    const row = e.target.closest('[data-menu]');
    held = false;
    if (row) hold = setTimeout(() => { held = true; openSheet(screen, 'menu', row.dataset.menu); }, 450);
    const front = e.target.closest('.ph-front .ph-chat');
    if (front && e.clientX - screen.getBoundingClientRect().left < 32) drag = { screen, front, x: e.clientX, by: 0 };
  });
  root.addEventListener('pointermove', (e) => {
    if (!drag) return;
    drag.by = Math.max(0, e.clientX - drag.x);
    drag.front.style.transition = 'none';
    drag.front.style.transform = `translateX(${drag.by}px)`;
  });
  const up = () => {
    clearTimeout(hold);
    if (!drag) return;
    drag.front.style.transition = ''; drag.front.style.transform = '';
    if (drag.by > 90) actions.back(drag.screen);
    drag = null;
  };
  root.addEventListener('pointerup', up);
  root.addEventListener('pointercancel', up);
  root.addEventListener('contextmenu', (e) => { if (e.target.closest('.is-live [data-menu]')) e.preventDefault(); });
}
