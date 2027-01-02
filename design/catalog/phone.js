// The phone app's screens (Android). Spec: design/components/android.md.
// Sample content is fictional.
//
// The Mac's window, folded onto one screen: the sidebar is the back layer
// (the backdrop gradient under the translucent tint), a chat is an opaque
// sheet that slides over it, and the folded sidebar's floating glass bar is
// the dock at the bottom. On the start page and in a chat the same glass
// becomes the composer and the Aitvaras button becomes Send. Every movement is a CSS transition on a token
// spring, switched by the data- attributes of .ph-screen.
import { card, command, allow, waitingBar, waitingCard } from './cards.js';
import { panelHtml } from './activity.js';

let d; // the catalog's helpers, set by addPhone

export const phoneGroups = [
  ['Try it', ['phone']],
  ['Screens', ['phone-home', 'phone-start', 'phone-aitvaras', 'phone-chat', 'phone-asks', 'phone-terminal', 'phone-composer', 'phone-sheets', 'phone-pages', 'phone-devices', 'phone-problems']],
  ['Around the app', ['phone-system', 'phone-rules']],
  ['Later', ['phone-later']],
];

const ic = (name, size = 20, cls = '') => d.icon(name, { size, cls });
const btn = (label, kind = 'secondary', act = '') => `<button class="btn ${kind}" ${act ? `data-ph="${act}"` : ''}>${label}</button>`;
const round = (name, title, act = '', cls = '') => `<button class="ph-round ${cls}" title="${title}" aria-label="${title}" ${act ? `data-ph="${act}"` : ''}>${ic(name)}</button>`;
const glyph = (name, state = null) => `<span class="glyph">${ic(name)}${state ? d.badgeHtml(state, 'sm') : ''}</span>`;
const sw = (on, act = '') => `<button class="ph-switch" role="switch" aria-checked="${on}" ${act ? `data-ph="${act}"` : 'data-ph="toggle"'}><i></i></button>`;
// The mark in the text color, for the Aitvaras button.
const plainMark = (px) => `<span class="dmask" style="--src:url(assets/dragon/headCut.svg);width:${px}px;height:${px}px"></span>`;
const ember = (px) => `<span class="dmask ember" style="--src:url(assets/dragon/headCut.svg);width:${px}px;height:${px}px"></span>`;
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
  full: ['shieldAlert', 'Full access', 'Skips routine approvals'],
};
// On a local model (composer.md, "Pickers"): the permanent lines.
const localModes = {
  ...modes,
  auto: ['sparkle', 'Auto', 'Asks more here, such as before commands you haven’t allowed. Text it reads can mislead it.'],
  full: ['shieldAlert', 'Full access', 'Only the sandbox limits it. Text it reads can mislead it.'],
};
const gauges = (five = 64, week = 13, ctx = 35) => `<button class="usage-mini" data-ph="sheet:usage" title="Usage" aria-label="Usage: 5 hours ${five}%, week ${week}%, context ${ctx}%"><span class="${five >= 85 ? 'g-high' : five >= 50 ? 'g-elevated' : 'g-low'}"></span><span class="g-low"></span><span class="ctx" style="--fill:${ctx}%"></span></button>`;
const modeFace = (mode) => `${ic(modes[mode][0], 17, mode === 'full' ? '' : 'dim')}${mode === 'full' ? '<span class="num">42m</span>' : ''}`;
const modeChip = (mode) => `<button class="chip ph-mode ${mode === 'full' ? 'risk' : ''}" data-ph="sheet:settings" title="${modes[mode][1]}" aria-label="${modes[mode][1]}">${modeFace(mode)}</button>`;
// While the user writes: one button opens the sheet, so the mode is in the model's.
const modeInModel = (mode) => `<span class="ph-mode-in ${mode === 'full' ? 'risk' : ''}">${modeFace(mode)}</span>`;
const tabs = [['chats', 'chat', 'Chats'], ['memory', 'memory', 'Memory'], ['activity', 'activity', 'Activity'], ['settings', 'settings', 'Settings']];

const dock = ({ mode = 'auto', text = '', placeholder = 'Message', waiting = 2, model = 'Opus', files = '', search = '', voice = '', line = '' } = {}) => `<div class="ph-dock">
    <div class="ph-glass glass">
      <div class="ph-bar"><i class="ph-pick"></i>${tabs.map(([id, name, label]) => `<button class="ph-tab" data-ph="tab:${id}" data-tab="${id}" title="${label}" aria-label="${label}">${ic(name, 24)}${id === 'activity' && waiting ? `<span class="wait-count">${waiting}</span>` : ''}</button>`).join('')}</div>
      <div class="ph-comp">
        ${files ? `<div class="ph-files">${files}</div>` : ''}${line ? `<div class="ph-line">${line}</div>` : ''}
        <div class="ph-editor" contenteditable="plaintext-only" spellcheck="false" role="textbox" aria-label="${placeholder}" data-placeholder="${voice ? '' : placeholder}">${text}</div>${voice ? `
        <div class="ph-voice"><button title="Discard recording" aria-label="Discard recording">${ic('x')}</button>${voice === 'recording' ? `${d.soundWave(62)}<span class="num">0:12</span>` : '<span class="ph-ph">Transcribing…</span>'}</div>` : ''}
        <div class="ph-tools"><button class="ph-attach" data-ph="sheet:attach" title="Attach" aria-label="Attach">${ic('paperclip')}</button>
          <button class="chip ph-model" data-ph="sheet:settings"><span class="agent-mark">${ic('cloud', 12)}</span>${mode === 'full' ? model.split(',')[0] : model}${modeInModel(mode)}</button><span class="grow"></span>${gauges()}${modeChip(mode)}<button class="ph-mic ${voice === 'recording' ? 'on' : ''}" title="${voice === 'recording' ? 'Stop and insert text' : 'Dictate'}" aria-label="${voice === 'recording' ? 'Stop and insert text' : 'Dictate'}" ${voice === 'transcribing' ? 'disabled' : ''}>${ic('mic')}</button></div>
      </div>
      <div class="ph-find"><button class="ph-attach" data-ph="home" title="Close" aria-label="Close">${ic('x')}</button><span class="ph-query">${search || '<span class="ph-ph">Search chats</span>'}</span></div>
    </div>
    <button class="ph-orb" data-ph="orb" title="Aitvaras" aria-label="Aitvaras: ask, or start something"><span class="o-new">${plainMark(34)}</span><span class="o-send">${ic('arrowUp', 22)}</span><span class="o-stop">${ic('stop', 18)}</span></button>
  </div>`;

const keyboard = () => `<div class="ph-keys" aria-hidden="true">${['qwertyuiop', 'asdfghjkl', 'zxcvbnm'].map((r, i) => `<div>${i === 2 ? '<i class="wide">⇧</i>' : ''}${[...r].map((c) => `<i>${c}</i>`).join('')}${i === 2 ? '<i class="wide">⌫</i>' : ''}</div>`).join('')}<div><i class="wide">?123</i><i>,</i><i class="space"></i><i>.</i><i class="wide">↵</i></div></div>`;

// ---------- the back layer: Chats, Memory, Activity, Settings ----------

const place = (id, title, body, { actions = '', lead = '' } = {}) => `<div class="ph-place" data-place="${id}"><header class="ph-title">${lead}<h1>${title}</h1><span class="grow"></span>${actions}</header>${body}</div>`;

const samples = {
  sync: { title: 'Fix flaky sync test', glyph: 'bug', project: 'Website', device: 'Home server', state: 'running', doing: 'Running the sync test 20 times', time: '0:38' },
  notes: { title: 'Draft release notes', glyph: 'doc', project: 'Website', device: 'Mac', state: 'needs', doing: 'Wants to run a command', time: '2 min' },
  migration: { title: 'Check the migration', glyph: 'list', project: 'Website', device: 'Home server', state: 'running', doing: 'Reading the old schema', time: '1:12' },
  branch: { title: 'Branch cleanup', glyph: 'branch', project: 'Website', device: 'Mac', state: null, doing: 'Mac', time: '2 d' },
  week: { title: 'Plan the week', glyph: 'calendar', project: 'Garden planner', device: 'Home server', state: 'finished', doing: 'Finished on Home server', time: '14 min' },
  chart: { title: 'Usage chart for the dashboard', glyph: 'chart', project: 'Garden planner', device: 'Home server', state: 'failed', doing: 'Failed: the data file is empty', time: '1 h' },
  script: { title: 'Migrate build script', glyph: 'terminal', project: 'Garden planner', device: 'Mac', state: 'stopped', doing: 'Stopped by you', time: '3 h' },
};
const chatRow = (id, { dim = false, sub = false, parent = false, draft = false, doing, time } = {}) => {
  const c = samples[id];
  return `<button class="ph-row ${c.state === 'needs' && !dim ? 'needs-row' : ''} ${dim ? 'is-away' : ''} ${sub ? 'is-sub' : ''}" data-ph="open:${id}" data-menu="${id}">${glyph(c.glyph, dim ? null : c.state)}<span class="ph-text"><b>${c.title}</b><span>${doing ?? c.doing}</span></span>${draft ? ic('pencil', 14, 'dim') : ''}${dim ? ic('copy', 14, 'dim') : ''}<span class="ph-time num">${time ?? c.time}</span>${parent ? ic('chevronDown', 18, 'dim') : ''}</button>`;
};
const count = (running, waiting) => running + waiting ? `<span class="active-count num ${waiting ? 'waits' : ''}" title="${[waiting && `${waiting} waiting`, running && `${running} running`].filter(Boolean).join(', ')}">${running + waiting}</span>` : '';
// A project's box, as in the Mac's sidebar.
const folder = (name, symbol, rows, { open = true, running = 0, waiting = 0, status = null, archived = 0, more = false } = {}) => `<section class="ph-folder" data-open="${open}"><div class="ph-folder-head"><button class="ph-fold" data-ph="fold" aria-expanded="${open}">${glyph(symbol, open ? null : status)}<b>${name}</b>${count(running, waiting)}</button><button class="ph-plus" data-ph="new:${name}" title="New chat in ${name}" aria-label="New chat in ${name}">${ic('plus', 19)}</button>${ic('chevronRight', 18, 'chev')}</div>
    ${rows.length ? `<div class="ph-rows"><div>${rows.join('')}${more ? '<button class="ph-more">Show more</button>' : ''}${archived ? `<button class="ph-more">Archived (${archived})${ic('chevronRight', 18)}</button>` : ''}</div></div>` : ''}</section>`;
// The general chat, first in the list as on the Mac's sidebar.
const aiRow = (waiting = 2) => `<button class="ph-row ph-ai" data-ph="aitvaras">${ember(28)}<span class="ph-text"><b>Aitvaras</b><span>${waiting ? 'What’s left on the garden plan?' : 'One chat for everything'}</span></span>${waiting ? `<span class="wait-count num" title="${waiting} waiting for you">${waiting}</span>` : ''}</button>`;
const homeActions = () => round('search', 'Search', 'search');
const chatsPlace = (body, waiting) => place('chats', 'Chats', `${aiRow(waiting)}${body ?? `
    ${folder('Website', 'globe', [chatRow('sync', { parent: true }), chatRow('migration', { sub: true }), chatRow('notes', { draft: true }), chatRow('branch')], { more: true, archived: 4, running: 2, waiting: 1 })}
    ${folder('Garden planner', 'home', [chatRow('week'), chatRow('chart'), chatRow('script')])}
    ${folder('Recipes app', 'food', [chatRow('branch', { doing: 'Home server', time: '5 d' })], { open: false, waiting: 1, status: 'needs' })}
    ${folder('Travel 2027', 'trip', [], { open: false })}
    <button class="ph-new-project" data-ph="sheet:project">${ic('folderPlus')}New project</button>`}`, { actions: homeActions() });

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
    ${card('terminal', 'Run a command', command('npm run build &amp;&amp; npm test'), btn('Deny', 'secondary', 'answer:Denied: npm run build && npm test') + btn('Allow once', 'primary', 'answer:Allowed: npm run build &amp;&amp; npm test'), { sub: 'Website, Draft release notes', cls: 'ask-notes' })}
    ${approval('week', 'Garden planner, Plan the week', 'Add 3 events', 'To the calendar “Garden”', 'calendar')}
    <div class="group">${setting('Log of', '', next('This phone'))}</div>
    ${group('Today', actRow('check', 'ok', 'Ran 14 commands', 'Fix flaky sync test, without asking', '14:32'), actRow('check', 'ok', 'Commit 3 files', 'Fix flaky sync test, you allowed it once', '14:10'), actRow('x', '', 'Push to origin', 'Fix flaky sync test, you denied it', '13:58'), actRow('exclamation', 'bad', 'Add 3 calendar events', 'Plan the week, the server didn’t answer', '11:05'))}
    ${group('Yesterday', actRow('check', 'ok', 'Moved a chat to Home server', 'Draft release notes', '18:20'))}`,
{ actions: round('search', 'Search activity') });

const settingsPlace = () => place('settings', 'Settings', `
    ${group('Devices', setting('Home server', 'Running 2 chats', next(), { lead: tile('server', 'finished') }), setting('Mac', 'Online', next(), { lead: tile('laptop', 'finished') }), setting('This phone', 'Notifications, appearance', next(), { lead: tile('phone') }), setting('Add device', '', next(), { lead: tile('plus') }))}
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

const askRun = card('terminal', 'Run a command', command('npm run build &amp;&amp; npm test'), `<button class="btn plain lead" data-ph="answer:Always allowed in Website">Always allow in Website</button>${btn('Deny', 'secondary', 'answer:Denied: npm run build && npm test')}${btn('Allow once', 'primary', 'answer:Allowed: npm run build && npm test')}`, { explained: 'Builds the website, then runs its tests.', says: 'Build the site and run its tests', cls: 'ask-notes' });

const bodies = {
  sync: () => `${user('Can you find out why the sync test fails on CI only?')}${finished('Read 6 files, edited 2', '1:12')}${answer}${user('Run it 20 times to be sure.')}${working('Running the sync test 20 times', 38)}`,
  notes: () => `${user('Draft the release notes for 0.2 and check that the site still builds.')}${finished('Read 11 files', '0:41')}<p>The notes are in <code>CHANGELOG.md</code>. I’d like to build the site before I call it done.</p>${askRun}`,
  week: () => `${user('Plan my week around the garden work.')}${finished('Read the calendar', '0:09')}<p>The two dry days are Wednesday and Friday, so sowing goes there and the indoor work fills Monday.</p><table><tr><th>Day</th><th>Garden</th></tr><tr><td>Mon</td><td>Sort seeds, 30 min</td></tr><tr><td>Wed</td><td>Sow tomatoes, 1 h</td></tr><tr><td>Fri</td><td>Prepare beds, 2 h</td></tr></table>`,
};
const head = (c, { sub, risk = false } = {}) => `<header class="ph-head">${round('chevronLeft', 'Back', 'back', 'glass')}<div class="ph-name"><button data-ph="sheet:menu" aria-label="Open the chat’s menu">${glyph(c.glyph, c.state)}</button><button class="ph-text" data-ph="sheet:rename" aria-label="Rename chat"><b>${c.title}${ic('pencil', 13, 'dim')}</b><span>${{ running: 'Working, ', needs: 'Waiting for you, ' }[c.state] ?? ''}${sub ?? `${c.project}, ${c.device}`}</span></button></div>${round('settings', `Settings of ${c.project}`, '', 'glass')}${round('search', 'Find in chat', '', 'glass')}${risk ? `<div class="ph-risk"><span class="chip risk">${ic('shieldAlert', 14)}Outside the sandbox</span></div>` : ''}</header>`;
const chatLayer = (c, body, opts = {}) => `<div class="ph-chat">${head(c, opts)}<div class="ph-scroll"><div class="column">${body}</div></div>${opts.below ?? ''}</div>`;

// ---------- the start page: ask Aitvaras, or start something ----------

const projects = ['Website', 'Garden planner', 'Recipes app', 'Travel 2027'];
const counts = (waiting = 2, fresh = 1) => `<span class="ph-counts">${waiting ? `<button class="count-chip glass" data-ph="sheet:waiting" aria-label="${waiting} waiting for you"><span class="needs-dot"></span>${waiting}</button>` : ''}${fresh ? `<button class="count-chip glass" data-ph="sheet:inbox" aria-label="${fresh} new in the inbox">${ic('inbox', 15)}${fresh}</button>` : ''}</span>`;
const toChip = (id, label, lead, to) => `<button class="chip" data-ph="to:${id}" aria-pressed="${id === to}">${lead}${label}</button>`;
const destinations = (to, ai) => `<div class="ph-to" role="group" aria-label="Goes to">${ai ? toChip('aitvaras', 'Aitvaras', ember(18), to) : ''}${projects.map((p) => toChip(p, p, ic('folder', 15, 'dim'), to)).join('')}</div>`;
const tileButton = (name, label, act) => `<button data-ph="${act}">${ic(name, 22)}<span>${label}</span></button>`;
const opt = (iconName, label, value, control) => setting(label, '', control ?? next(value), { lead: tile(iconName), act: control ? '' : 'sheet:settings' });
const startMid = (to, { later = true } = {}) => (to === 'aitvaras' ? `
    <div class="ph-hello">${mark(76)}<h2>What’s on your mind?</h2><div class="ph-chips">${['What needs me?', 'What’s running?'].map((q) => `<button class="chip" data-ph="ask:${q}">${q}</button>`).join('')}</div></div>
    <button class="ph-continue" data-ph="aitvaras">${ic('chat', 20)}<span class="ph-text"><b>Continue</b><span>What’s left on the garden plan?</span></span>${ic('chevronRight', 17, 'dim')}</button>
    <div class="ph-tiles">${tileButton('folderPlus', 'New project', 'sheet:project')}${later ? tileButton('mic', 'Meeting', 'sheet:meeting') + tileButton('audioLines', 'Talk', 'sheet:talk') : ''}</div>` : `
    <div class="ph-hello"><h2>What should happen in ${to}?</h2></div>
    ${group('', opt('server', 'Device', 'Home server'), opt('cloud', 'Model', 'Opus, Medium'), opt('sparkle', 'Permissions', 'Auto'), opt('branch', 'Own worktree', '', sw(false)))}`);

// Typing also finds: chats, projects, places. A sentence matches nothing, so
// the page stays calm while you write a message.
const findable = () => [
  ...projects.map((p) => ['folder', p, 'New chat in this project', `to:${p}`]),
  ...Object.entries(samples).map(([id, c]) => [c.glyph, c.title, `${c.project}, ${c.device}`, `open:${id}`]),
  ['server', 'Home server', 'Device', 'tab:settings'], ['memory', 'Memory', 'Place', 'tab:memory'], ['activity', 'Activity', 'Place', 'tab:activity'], ['settings', 'Settings', 'Place', 'tab:settings'],
  ['mic', 'Record a meeting', 'Action', 'sheet:meeting'], ['folderPlus', 'New project', 'Action', 'sheet:project'],
];
const esc = (t) => t.replace(/[&<>"]/g, (c) => `&#${c.charCodeAt(0)};`);
const matches = (q) => {
  const words = q.toLowerCase().split(/\s+/).filter(Boolean);
  if (!words.length) return [];
  return findable().filter(([, title]) => { const t = title.toLowerCase().split(/\s+/); return words.every((w) => t.some((x) => x.startsWith(w))); }).slice(0, 4);
};
const results = (q) => {
  const hits = matches(q);
  return `${hits.length ? `<div class="group ph-found">${hits.map(([g, t, sub, act]) => setting(t, sub, next(), { lead: tile(g), act })).join('')}${setting(`Search messages for “${esc(q)}”`, '', next(), { lead: tile('search'), act: 'search' })}</div>` : ''}`;
};
const startPage = (to = 'aitvaras', { q = '', later = true, ai = true } = {}) => `<div class="ph-place ph-startpage" data-place="start"><header class="ph-head">${round('x', 'Close', 'home', 'glass')}<span class="grow"></span>${ai ? counts() : ''}</header>
    <div class="ph-mid">${q ? results(q) : startMid(to, { later })}</div>${destinations(to, ai)}</div>`;

// ---------- Aitvaras, the general chat ----------

const approval = (id, where, title, detail, iconName) => card(iconName, title, iconName === 'terminal' ? command(detail) : `<p>${detail}</p>`, btn('Deny', 'secondary', `answer:Denied: ${title}`) + btn('Approve', 'primary', `answer:Approved: ${title}`), { sub: where, cls: `ask-${id}` });
const delegation = (project, brief) => card('send', `Delegate to ${project}`, `<div class="ph-brief" contenteditable="plaintext-only" spellcheck="false" aria-label="The first message in the chat">${brief}</div>
    <div class="ph-chips"><button class="chip" data-ph="sheet:settings">${ic('server', 15, 'dim')}Home server</button><button class="chip" data-ph="sheet:settings"><span class="agent-mark">${ic('cloud', 12)}</span>Opus</button><button class="chip" data-ph="sheet:settings">${ic('shield', 15, 'dim')}Ask</button></div>`,
  btn('Dismiss', 'secondary', 'answer:Dismissed') + btn('Start', 'primary', `answer:Started in ${project}, New chat`), { sub: 'New chat. You can edit its first message' });
const aiBodies = {
  earlier: () => `${user('What’s left on the garden plan?')}<p>Two things: sow the tomatoes on Wednesday, and prepare the beds on Friday. The seeds are sorted.</p>`,
  needs: () => `${user('What needs me?')}<p>Two approvals. The first one only builds and tests:</p>${approval('notes', 'Website, Draft release notes', 'Run a command', 'npm run build &amp;&amp; npm test', 'terminal')}<p>The other one changes your calendar:</p>${approval('week', 'Garden planner, Plan the week', 'Add 3 events', 'To the calendar “Garden”', 'calendar')}`,
  running: () => `${user('What’s running?')}<p>One chat: <b>Fix flaky sync test</b> on Home server. It’s running the test 20 times and is at 14.</p>`,
  fresh: () => `${user('What’s new?')}<p><b>Plan the week</b> finished, and the usage chart failed because its data file is empty. Should I have an agent look at the file?</p>`,
  delegate: (text = 'The site’s dark mode is hard to read on the pricing page. Can someone fix that?', project = 'Website') => `${user(text)}<p>That’s work for ${project}. I’d start this chat there:</p>${delegation(project, esc(text))}`,
};
const aiChat = (body, { below = '' } = {}) => `<div class="ph-chat is-ai"><header class="ph-head">${round('chevronLeft', 'Back', 'back', 'glass')}<div class="ph-name">${ember(26)}<span class="ph-text"><b>Aitvaras</b><span>All projects</span></span></div>${counts()}</header><div class="ph-scroll"><div class="column">${body}</div></div>${below}</div>`;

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
const modeTile = (id, on, names = modes) => `<button class="ask-option ${on ? 'on' : ''} ${id === 'full' ? 'is-risk' : ''}" data-ph="mode:${id}" role="radio" aria-checked="${on}"><span class="ph-mode-icon">${ic(names[id][0], 19)}</span><span class="grow"><b>${names[id][1]}</b><span>${names[id][2]}</span></span>${on ? ic('check', 18) : ''}</button>`;
const sheets = {
  settings: (mode = 'auto', local = false, accounts = false) => sheet(`
    <div class="group-title">Device</div>${pick([`${ic('server', 16)}Home server`, `${ic('laptop', 16)}Mac`], 0, 'seg')}
    <div class="group-title">Model</div>${accounts ? `<div class="ask-options" role="radiogroup">${[['Claude Code', 'Has a session, 12 new'], ['Claude Code (Work)', 'Runs this chat'], ['Codex', 'Starts fresh'], ['Local', 'Starts fresh']].map(([name, note], i) => `<button class="ask-option ${i === 1 ? 'on' : ''}" data-ph="close" role="radio" aria-checked="${i === 1}"><span class="grow"><b>${name}</b><span>${note}</span></span>${i === 1 ? ic('check', 18) : ''}</button>`).join('')}</div>` : pick(['Claude Code', 'Codex', 'Local'], local ? 2 : 0, 'seg')}
    <div class="ph-models">${(local ? [['Qwen 3 4B', '32k'], ['Gemma 3 12B', 'Not running']] : [['Opus', 'Strongest'], ['Sonnet', 'Faster'], ['Haiku', 'Quick tasks']]).map(([m, hint], i) => `<button class="ask-option ${i === 0 ? 'on' : ''}" data-ph="model:${m}"><span><b>${m}</b><span>${hint}</span></span></button>`).join('')}</div>
    ${local ? '' : `<div class="ph-effort"><span>Effort</span>${pick(['Low', 'Medium', 'High', 'Max'], 1, 'effort')}</div>`}
    <div class="group-title">Permissions</div><div class="ask-options" role="radiogroup">${mode === 'full' ? `<button class="ask-option" data-ph="mode:ask"><span class="ph-mode-icon">${ic('x', 19)}</span><span class="grow"><b>End Full access</b></span></button>` : ''}${Object.keys(modes).map((m) => modeTile(m, m === mode, local ? localModes : modes)).join('')}${local && mode === 'full' ? `<button class="ask-option is-risk" data-ph="close"><span class="ph-mode-icon">${ic('shieldAlert', 19)}</span><span class="grow"><b>Leave the sandbox…</b></span></button>` : ''}</div>
    ${mode === 'full' ? `<div class="ph-ends"><span>Ends in <b class="num">42 min</b></span>${btn('Add an Hour')}${btn('No Time Limit')}</div>` : ''}`, 'Chat settings'),
  usage: () => sheet(`<h2>Claude usage</h2>${[['5 hours', 64, 'g-elevated', 'Resets at 16:00', 40], ['Week', 13, 'g-low', 'Resets on Monday at 9:00', 43], ['Opus, week', 88, 'g-high', 'Resets on Monday at 9:00', 90]].map(([what, pct, g, when, passed]) => `<div class="ph-limit"><div><b>${what}</b><b class="num">${pct}%</b></div><div class="ph-meter"><i class="${g}" style="width:${pct}%"></i><i class="tick" style="left:${passed}%"></i></div><span>${when}</span></div>`).join('')}
    <div class="ph-limit"><div><b>Context</b><b class="num">35%</b></div><div class="ph-meter"><i class="ph-ctx" style="width:35%"></i></div><span>Aitvaras added 48 KB since the last reset. How full this chat is</span></div>${btn('Compact Now')}`, 'Usage'),
  waiting: () => sheet(`<h2>Waiting for you</h2>${approval('notes', 'Website, Draft release notes', 'Run a command', 'npm run build &amp;&amp; npm test', 'terminal')}${approval('week', 'Garden planner, Plan the week', 'Add 3 events', 'To the calendar “Garden”', 'calendar')}`, 'Waiting for you'),
  inbox: () => sheet(`<h2>New</h2><div class="group">${setting('Weekly planning', 'Meeting finished: summary and 3 action items', '<span class="ph-time num">11:30</span>', { lead: tile('mic') })}</div>${btn('Ask What Came Out of It', 'secondary', 'ask:What’s new?')}`, 'New'),
  project: () => sheet(`<h2>New project</h2><label class="ask-option own"><input placeholder="Name" aria-label="Name"></label>
    <div class="group-title">Folders</div><div class="group">${setting('Home server', '~/Aitvaras/Projects/', ic('chevronRight', 14, 'dim'), { lead: tile('server') })}${setting('Mac', 'Not on this device', ic('chevronRight', 14, 'dim'), { lead: tile('laptop') })}</div>
    <div class="group-title">Files and devices</div><div class="group">${setting('Files', 'I sync it myself', ic('chevronRight', 14, 'dim'))}${setting('New chats run on', 'The device you start them on', ic('chevronRight', 14, 'dim'))}${setting('Copies of chats', 'On all devices', ic('chevronRight', 14, 'dim'))}</div>${btn('Create', 'primary', 'close')}`, 'New project'),
  meeting: () => sheet(`<div class="ph-record"><span class="ph-ring still"><span class="svc-icon">${ic('mic', 34)}</span></span><h2>Record a meeting</h2><p>It becomes a chat with a live transcript, answers while you talk, and a summary.</p></div>
    <div class="group-title">Goes to</div><div class="ph-chips"><button class="chip" aria-pressed="true">General</button>${projects.slice(0, 2).map((p) => `<button class="chip" aria-pressed="false">${p}</button>`).join('')}</div>
    <p class="ph-fine">Tell everyone that you’re recording.</p>${btn('Start Recording', 'primary', 'close')}`, 'Record a meeting'),
  talk: () => sheet(`<div class="ph-record"><span class="ph-ring"><span class="svc-icon">${ic('audioLines', 34)}</span></span><h2>Listening…</h2><p>Just talk. Aitvaras answers aloud.</p></div>${btn('Stop', 'secondary', 'close')}`, 'Talk'),
  attach: () => sheet(`<div class="ph-actions3">${[['image', 'Photos'], ['camera', 'Camera'], ['doc', 'Files']].map(([i, l]) => `<button data-ph="close"><span>${ic(i, 24)}</span>${l}</button>`).join('')}</div>`, 'Attach'),
  rename: (id = 'notes') => sheet(`<div class="ph-menu-head"><span class="ph-text"><b>Rename chat</b></span></div><span class="s-field">${(samples[id] ?? samples.notes).title}</span>${btn('Rename', 'primary', 'close')}`, 'Rename chat'),
  menu: (id = 'notes') => sheet(`<div class="ph-menu-head">${glyph((samples[id] ?? samples.notes).glyph, (samples[id] ?? samples.notes).state)}<span class="ph-text"><b>${(samples[id] ?? samples.notes).title}</b><span>${(samples[id] ?? samples.notes).project}, ${(samples[id] ?? samples.notes).device}</span></span></div>
    <div class="ph-menu">${[['pencil', 'Rename'], ['sparkle', 'Choose glyph'], ['moveTo', 'Move to…'], ['archive', 'Archive'], ['trash', 'Delete…']].map(([i, l]) => `<button data-ph="close" class="${i === 'trash' ? 'danger' : ''}">${ic(i, 20)}${l}</button>`).join('')}</div>`, 'Chat'),
};

// ---------- static screens built from the layers ----------

const home = (opts = {}, attrs = '') => phone(`${chatsPlace(opts.body, opts.waiting)}${dock({ waiting: opts.waiting ?? 2, ...opts.dock })}${opts.sheet ?? ''}`, { ...opts, attrs: `data-view="home" data-place="chats" ${opts.sheet ? 'data-sheet' : ''} ${attrs}` });
const start = (to, { keys = false, dockOpts = {}, sheetHtml = '', page: pageOpts = {}, ...opts } = {}) => phone(`${startPage(to, pageOpts)}${dock({ placeholder: to === 'aitvaras' ? 'Ask or find' : 'First message', ...dockOpts })}${keys ? keyboard() : ''}${sheetHtml}`, { ...opts, attrs: `data-view="start" data-place="chats" data-to="${to === 'aitvaras' ? to : 'project'}" ${dockOpts.text ? 'data-text' : ''} ${keys ? 'data-keys data-compose' : ''} ${sheetHtml ? 'data-sheet' : ''}` });
const aitvaras = (body, { dockOpts = {}, sheetHtml = '', ...opts } = {}) => phone(`${aiChat(body)}${dock({ placeholder: 'Ask Aitvaras', ...dockOpts })}${sheetHtml}`, { ...opts, attrs: `data-view="chat" data-place="chats" data-to="aitvaras" ${sheetHtml ? 'data-sheet' : ''}` });
const onPlace = (id, render, opts) => phone(render() + dock(), { ...opts, attrs: `data-view="home" data-place="${id}"` });
const chat = (c, body, { dockOpts = {}, attrs = '', sheetHtml = '', keys = false, ...opts } = {}) => phone(`${chatLayer(c, body, opts)}${opts.replace ?? dock(dockOpts)}${keys ? keyboard() : ''}${sheetHtml}`, { ...opts, attrs: `data-view="chat" data-place="chats" ${dockOpts.text ? 'data-text' : ''} ${sheetHtml ? 'data-sheet' : ''} ${keys ? 'data-keys data-compose' : ''} ${attrs}` });
const page = (title, hero, body, opts) => phone(`<div class="ph-place ph-page" data-place="chats"><header class="ph-head">${round('chevronLeft', 'Back', '', 'glass')}<div class="ph-name"><span class="ph-text"><b>${title}</b></span></div></header>${hero}${body}</div>`, { ...opts, attrs: 'data-view="home" data-place="chats"' });
const welcome = (inner, opts) => phone(`<div class="ph-welcome">${inner}</div>`, { ...opts, attrs: 'data-view="home"' });

export function addPhone(helpers) {
  d = helpers;
  const { section } = d;

  section('phone', 'The app', 'This one works. The dragon button is where everything starts: ask Aitvaras, pick a project for a new chat, or type a few letters to jump somewhere (try “gar”). You can also open a chat, swipe back from the left edge, hold a chat for its menu, answer cards and change the settings from the composer.', () => `
    <div class="row" style="margin-bottom:14px"><span class="label">Backdrop</span><div class="presets">${['dusk', 'ember', 'sea', 'moss', 'graphite'].map((b) => `<button class="p ${d.state.backdrop === b ? 'on' : ''}" data-b="${b}" title="${b}" style="background:linear-gradient(135deg, var(--backdrop-${b}))"></button>`).join('')}</div></div>
    ${d.panes(() => `<div class="ph-set">${phone(`${chatsPlace()}${memoryPlace()}${activityPlace()}${settingsPlace()}${startPage()}<div class="ph-front"></div>${dock({ waiting: 2 })}<div class="ph-sheets"></div>`, { cls: 'is-live', attrs: 'data-view="home" data-place="chats" data-to="aitvaras"' })}</div>`)}`);

  section('phone-home', 'Chats', 'The sidebar as the first screen. A row says what the chat is doing, so most of the time you don’t need to open it.', () => set(
    () => home({ caption: 'Chats', note: 'States, colors and the amber row are the sidebar’s' }),
    () => home({ caption: 'A device is away', note: 'Its chats stay readable as copies', waiting: 0, body: `<button class="ph-notice">${ic('cloud', 18)}<span>Mac is offline since 8:15</span></button>${folder('Website', 'globe', [chatRow('sync'), chatRow('notes', { dim: true, doing: 'Copy from Mac', time: '2 h' }), chatRow('branch', { dim: true, doing: 'Copy from Mac' })], { running: 1 })}${folder('Garden planner', 'home', [chatRow('week'), chatRow('script', { dim: true, doing: 'Copy from Mac', time: '5 h' })])}` }),
    () => phone(`<div class="ph-place" data-place="chats"><div class="ph-hits"><div class="group-title">Chats</div>${chatRow('sync')}<div class="group-title">Messages</div>${[['bug', 'Fix flaky sync test', 'On slow runners the <mark>merge</mark> takes longer, so…', '14:02'], ['branch', 'Branch cleanup', 'Delete the branches that are <mark>merge</mark>d into main?', 'Sun'], ['terminal', 'Migrate build script', '…waits for the <mark>merge</mark> queue before it…', 'Dec 12']].map(([g, t, x, w]) => `<button class="ph-row">${glyph(g)}<span class="ph-text"><b>${t}</b><span>${x}</span></span><span class="ph-time num">${w}</span></button>`).join('')}</div></div>${dock({ search: 'merge<i class="ph-caret"></i>' })}${keyboard()}`, { caption: 'Search', note: 'The bar becomes the field, at your thumb', attrs: 'data-view="find" data-place="chats" data-keys' }),
    () => home({ caption: 'No chats yet', waiting: 0, body: `<div class="ph-empty"><h2>No chats yet</h2><p>Press the dragon to start one, or start it on your Mac. It shows up on both.</p></div>` })));

  section('phone-start', 'The Aitvaras button', 'One button for everything you want done. It opens a page with one field: what you write goes to Aitvaras, or to a new chat in the project you pick below. The field also finds chats, projects and places, so it is the quick way to anywhere.', () => set(
    () => start('aitvaras', { caption: 'Ask, or start something', note: 'Meeting and Talk join once they exist' }),
    () => start('Website', { caption: 'New chat in a project', note: 'With the Mac’s options, on your last choices. The + of a project opens this too' }),
    () => start('aitvaras', { caption: 'Quick access', note: 'Finds while you type. Send still asks Aitvaras', keys: true, page: { q: 'gar' }, dockOpts: { text: 'gar' } }),
    () => start('Website', { caption: 'Before the Aitvaras chat exists', note: 'The same page, straight on the project you used last', page: { ai: false } })));

  section('phone-aitvaras', 'Aitvaras, the general chat', 'One chat above all projects, the same one as on the Mac. She knows every project and chat, answers right away or hands the work to a project. It is the first row in Chats, and what you ask on the start page lands here.', () => set(
    () => aitvaras(aiBodies.needs(), { caption: 'What needs me?', note: 'Cards come only when you ask' }),
    () => aitvaras(aiBodies.delegate(), { caption: 'Handing work over', note: 'Nothing starts before you press Start' }),
    () => aitvaras(aiBodies.running(), { caption: 'The waiting list', note: 'From the count at the top right', sheetHtml: sheets.waiting() }),
    () => aitvaras(`${aiBodies.earlier()}<div class="user-msg queued"><div>Remind me to buy potting soil.</div><span class="queued-note">${ic('clock', 13)}Queued, delivers when Home server is online</span></div>`, { caption: 'Her device is away', note: 'Your message waits on the phone and is delivered later' })));

  section('phone-chat', 'Chat', 'The text gets the whole width and no lines or bars around it: it fades out under the header and runs beneath the glass.', () => set(
    () => chat(samples.sync, bodies.sync(), { caption: 'Answer and a running turn', attrs: 'data-running' }),
    () => chat(samples.sync, `${user('Can you find out why the sync test fails on CI only?')}${panelHtml()}<div class="after-panel"></div>`, { caption: 'The activity panel', note: 'Opens in place from the working pill', attrs: 'data-running' }),
    () => chat({ ...samples.sync, state: 'running' }, `${user('Upgrade the packages and get the tests green.')}${working('Installing 214 packages', 52)}`, { caption: 'Full access', note: 'The minutes left stay in view', risk: true, dockOpts: { mode: 'full' }, attrs: 'data-running' }),
    () => chat({ ...samples.week, state: null }, bodies.week().replace('Plan my week around the garden work.', 'And the plan for this week?'), { caption: 'Going back', note: 'Swipe right in the chat, or from the edge: the sheet follows your finger, and the composer turns back into the bar', cls: 'is-peek' }).replace('data-view="chat"', 'data-view="home"').replace('<div class="ph-chat">', `${chatsPlace()}<div class="ph-chat">`)));

  section('phone-asks', 'When a chat needs you', 'The cards of the Mac at touch size. The answer sits at the bottom of the card, the main one at the right, where the thumb is.', () => set(
    () => chat(samples.notes, bodies.notes(), { caption: 'Approval' }),
    () => chat(samples.notes, `${user('Clean up and publish the branch.')}${card('terminal', 'Run a command', command('rm -rf target &amp;&amp; git push <span class="ph-nb">--force</span>', ['Deletes files', 'Rewrites git history']), allow(false), { tone: 'risk', says: 'Clean up and publish the branch' })}`, { caption: 'Risky approval', note: 'Says what makes it risky, on the command itself' }),
    () => chat(samples.sync, `${user('Make the test wait longer.')}${card('question', 'Which timeout should the test use?', `<div class="ask-options" role="radiogroup"><button class="ask-option on" data-ph="option"><i class="ask-radio"></i><span><b>5 seconds</b><span>Fails fast on CI</span></span></button><button class="ask-option" data-ph="option"><i class="ask-radio"></i><span><b>30 seconds</b><span>Tolerates slow runners</span></span></button><label class="ask-option own">${ic('pencil', 18)}<input placeholder="Something else…" aria-label="Your own answer"></label></div>`, btn('Answer', 'primary'))}`, { caption: 'Question' }),
    () => chat(samples.sync, `${user('Plan it first.')}${card('plan', 'Plan', '<ul class="steps"><li class="pending"><span class="mark"></span>Replace the fixed wait with the merged event</li><li class="pending"><span class="mark"></span>Add a 5 s timeout with a clear message</li><li class="pending"><span class="mark"></span>Run the test 20 times on CI</li></ul>', btn('Keep planning') + btn('Approve plan', 'primary'), { sub: '3 steps' })}${resolved('Allowed: npm test')}${resolved('Answered on Mac')}`, { caption: 'Plan, and decided cards', note: 'A decided card becomes one quiet line' }),
    () => chat(samples.sync, user('Make the test wait longer.'), { caption: 'Another chat needs you', note: 'A bar below the header, in any chat', below: `<div class="ph-any">${waitingBar(1)}</div>` }),
    () => chat(samples.sync, user('Make the test wait longer.'), { caption: 'Its card, on top', note: 'The whole card. Back puts it away and answers nothing', below: `<div class="ph-any is-open">${waitingCard(card('terminal', 'Run a command', command('npm run build'), allow(false), { says: 'Build the site' }), { chat: 'Draft release notes', device: 'Mac' })}</div>` })));

  const term = ({ head, time = '', cmd, risks = [], place = true, out = '', keys = '', foot = '' }) => `<div class="ph-term"><div class="ph-term-head">${head}<span class="num dim">${time}</span><button class="btn plain icon-only" aria-label="Close the terminal">${ic('x', 18)}</button></div>${place ? `${risks.length ? command(cmd, risks) : `<div class="terminal"><div class="cmd"><span class="prompt">$</span> ${cmd}</div></div>`}<div class="ph-term-place">On Home server, in the folder website. With your rights there, outside the sandbox.</div>` : ''}${out ? `<div class="terminal ph-term-out">${out}</div>` : '<span class="grow"></span>'}${keys}${foot ? `<div class="ph-term-foot">${foot}</div>` : ''}</div>`;
  const termKeys = (held = false) => `<div class="ph-term-keys">${['Esc', 'Tab', 'Ctrl', '‹', '⌄', '⌃', '›', 'Paste'].map((k) => `<button class="${held && k === 'Ctrl' ? 'on' : ''}">${k}</button>`).join('')}</div>`;
  const question = '<div>Need to install the following packages:</div><div>create-website@2.1.0</div><div>Ok to proceed? (y) <span class="s-caret"></span></div>';
  section('phone-terminal', 'Terminal', 'A command an agent suggests has a Run button that names the device it runs on. Its terminal is a page over the chat, with the keys a phone’s keyboard doesn’t have.', () => set(
    () => chat(samples.sync, `<p>The project isn’t created yet. It asks a question on the way, so run it yourself:</p><div class="s-code-block"><div class="s-code-head">bash<span class="grow"></span>${btn(`${ic('play', 14)}Run on Home server`, 'plain')}${btn('Copy', 'plain')}</div><pre>npm create website</pre></div>`, { caption: 'A suggested command' }),
    () => phone(term({ head: `${ic('shieldAlert', 18)}<b class="risk">Run this command?</b>`, cmd: 'sudo rm -rf /opt/website-cache', risks: ['Admin rights', 'Deletes files'], foot: btn('Cancel') + btn('Run', 'primary') }), { caption: 'With a warning', note: 'The whole command shows first' }),
    () => phone(term({ head: '<span class="spin-dot"></span><b>Running</b>', time: '0:08', cmd: 'npm create website', out: question, keys: termKeys(), foot: btn('Send to Chat', 'plain') + btn('Stop') }), { caption: 'It runs' }),
    () => phone(`${term({ head: `<span class="spin-dot"></span><b>Running</b>${btn('Stop')}`, time: '0:12', place: false, out: question, keys: termKeys(true) })}${keyboard()}`, { caption: 'Typing', note: 'The output keeps the room; Ctrl holds for the next key', attrs: 'data-keys' }),
    () => phone(term({ head: `${ic('wifiOff', 18)}<b>Home server can’t be reached. What runs there goes on.</b>`, time: '2:31', cmd: 'sudo apt upgrade', out: '<div>Unpacking website-tools (2.4) …</div>', foot: btn('Stop') }), { caption: 'Its device is away' })));

  const changed = (letter, name, dir, cls = '') => `<div class="setting"><span class="s-change ${cls}">${letter}</span><span class="text">${name}${dir ? `<span class="hint">${dir}</span>` : ''}</span>${ic('chevronRight', 17)}</div>`;
  const diffRow = (cls, n, text) => `<div class="s-dl ph-dl ${cls}"><span class="ln">${n}</span><span class="sg">${{ add: '+', del: '−' }[cls] ?? ''}</span><span>${text}</span></div>`;
  const changesPage = (title, sub, body, foot) => `<div class="ph-term"><div class="ph-term-head"><button class="btn plain icon-only" aria-label="Back">${ic('chevronLeft', 20)}</button><span class="ph-text"><b>${title}</b><span class="dim">${sub}</span></span></div>${body}<span class="grow"></span>${foot}</div>`;
  const inBranch = (n) => `${n} in aitvaras/chat-7f3a`;
  const commitFoot = `<div class="ph-well">Wait for the merged event</div><div class="ph-term-foot">${btn('Discard…', 'destructive')}${btn('Commit', 'primary')}</div>`;
  section('phone-changes', 'Changes', 'The files a chat changed, on the device it runs on. A chip with the branch opens the page; a file opens its diff.', () => set(
    () => phone(changesPage('Changes', inBranch('3 files'), `${changed('M', 'sync_test.rs', 'src/sync')}${changed('N', 'timeout.rs', 'src/sync')}${changed('M', 'ci.yml', '')}`, commitFoot), { caption: 'The files' }),
    () => phone(changesPage('sync_test.rs', 'src/sync', `<div class="s-diff">${diffRow('', 41, 'async fn merges_both_logs() {')}${diffRow('del', 42, '    sleep(Duration::from_millis(200)).await;')}${diffRow('add', 42, '    timeout(FIVE_SECONDS, sync.merged()).await.expect("the logs never merged");')}${diffRow('', 43, '    assert_eq!(log.entries().len(), 3);')}</div>`, commitFoot), { caption: 'One file', note: 'Long lines break' }),
    () => phone(changesPage('Changes', 'aitvaras/chat-7f3a', '<div class="ph-empty"><h2>Everything is committed</h2><p>aitvaras/chat-7f3a is 1 commit ahead of origin.</p></div>', `<p class="dim">1 commit to push</p><div class="ph-term-foot">${btn('Push…')}${btn('Create Pull Request…', 'primary')}</div>`), { caption: 'Committed' }),
    () => phone(changesPage('Changes', '', `<div class="ph-empty"><h2>Can’t show the changes</h2><p>Home server is offline.</p>${btn('Try Again', 'primary')}</div>`, ''), { caption: 'Its device is away' })));

  const fileChip = (name, sub, iconName) => `<span class="ph-file">${ic(iconName, 18)}<span><b>${name}</b><span>${sub}</span></span><button aria-label="Remove">${ic('x', 14)}</button></span>`;
  section('phone-composer', 'Composer', 'One line until you type. Then it grows upward with the model, and Send turns Dusk. In a running chat Send becomes Stop.', () => set(
    () => chat({ ...samples.week, state: null }, bodies.week(), { caption: 'One line' }),
    () => chat({ ...samples.week, state: null }, bodies.week(), { caption: 'Typing', keys: true, dockOpts: { text: 'Move the sowing to Thursday, and' } }),
    () => chat({ ...samples.week, state: null }, bodies.week(), { caption: 'With files', attrs: 'data-compose data-files', dockOpts: { text: 'Does this plan fit?', files: fileChip('Garden.jpg', 'JPEG, 1.4 MB', 'image') + fileChip('beds.pdf', 'PDF, 2.1 MB', 'doc') } }),
    () => chat({ ...samples.week, state: null }, bodies.week(), { caption: 'Dictating', note: 'The mic again puts the text into the message, Send sends it, ✕ discards', attrs: 'data-compose data-text', dockOpts: { voice: 'recording' } }),
    () => chat({ ...samples.week, state: null }, bodies.week(), { caption: 'Becoming text', attrs: 'data-compose', dockOpts: { voice: 'transcribing' } }),
    () => chat({ ...samples.week, state: null }, bodies.week(), { caption: 'A call took the microphone', note: 'Nothing said is lost', attrs: 'data-compose data-line', dockOpts: { line: 'The recording was interrupted (0:42). <button>Try Again</button> <button>Delete</button>' } }),
    () => chat({ ...samples.notes, state: null }, `${user('Draft the release notes for 0.2.')}${finished('Read 11 files', '0:41')}<p>The notes are in <code>CHANGELOG.md</code>.</p>`, { caption: 'A copy', note: 'Its device is away; one line takes the composer’s place', replace: `<div class="ph-replace glass">${ic('copy', 18)}<span>A copy. Mac is offline.</span></div>` })));

  section('phone-sheets', 'Sheets', 'One level: everything about a chat’s settings is on one sheet, nothing opens another. A swipe down or a tap outside closes it.', () => set(
    () => chat({ ...samples.week, state: null }, bodies.week(), { caption: 'Chat settings', note: 'Device, model, effort and permissions at once', sheetHtml: sheets.settings() }),
    () => chat({ ...samples.week, state: null }, bodies.week(), { caption: 'Several accounts of one agent', note: 'A tile each, with what switching to it does', dockOpts: { model: 'Opus · Work' }, sheetHtml: sheets.settings('auto', false, true) }),
    () => chat({ ...samples.week, state: null }, bodies.week(), { caption: 'In Full access', risk: true, dockOpts: { mode: 'full' }, sheetHtml: sheets.settings('full') }),
    () => chat({ ...samples.week, state: null }, bodies.week(), { caption: 'In Full access on a local model', risk: true, dockOpts: { mode: 'full', model: 'Qwen 3 4B' }, sheetHtml: sheets.settings('full', true) }),
    () => chat({ ...samples.week, state: null }, bodies.week(), { caption: 'Usage', note: 'The tick is how much of the time has passed', sheetHtml: sheets.usage() }),
    () => home({ caption: 'Hold a chat', sheet: sheets.menu('notes') }),
    () => chat({ ...samples.week, state: null }, bodies.week(), { caption: 'Attach', sheetHtml: sheets.attach() })));

  section('phone-pages', 'Memory, Activity, Settings', 'The other places lie on the same backdrop, with their rows on glass groups.', () => set(
    () => onPlace('memory', memoryPlace, { caption: 'Memory' }),
    () => onPlace('activity', activityPlace, { caption: 'Activity', note: 'What waits for you comes first; its title opens the chat' }),
    () => onPlace('settings', settingsPlace, { caption: 'Settings', note: 'Devices first: they’re what you check on a phone' }),
    () => page('Garden planner', '', `${group('Instructions', setting('Short answers. Metric units. Name plants in English.', '', next()))}
      ${group('Folders', setting('Home server', '~/projects/garden', next(), { lead: tile('server') }), setting('Mac', 'No folder yet', btn('Choose…'), { lead: tile('laptop') }))}
      ${group('New chats', setting('Model', '', next('Opus, Medium')), setting('Permissions', '', next('Auto')))}
      ${group('Builds', setting('Setup command', 'npm ci', next()), setting('Build caches', '1.2 GB on Home server', btn('Clear')))}`, { caption: 'Project' })));

  section('phone-devices', 'Devices and pairing', 'The first start is the dragon and one decision. A device’s page starts with how it is doing.', () => set(
    () => welcome(`<div class="ph-hero">${mark(132)}<h1>Aitvaras</h1><p>Your agents run on your Mac or server. Pair this phone to follow them, answer them and start new work.</p></div><div class="ph-foot">${btn(`${ic('qrCode', 20)}Scan Code`, 'primary')}${btn('Paste Link', 'plain')}</div>`, { caption: 'First start' }),
    () => phone(`<div class="ph-camera"><div class="ph-target">${qrSample()}</div><p>On your Mac: Settings, Add device</p></div><header class="ph-head on-dark">${round('x', 'Close', '', 'glass')}</header>`, { caption: 'Scan', status: true, attrs: 'data-view="home"' }),
    () => welcome(`<div class="ph-hero"><span class="ph-ring still"><span class="svc-icon">${ic('fingerprint', 38)}</span></span><h2>Pair with Home server?</h2><p>Android asks for your fingerprint, face or PIN, so only you can pair this phone.</p></div><div class="ph-foot">${btn('Continue', 'primary')}${btn('Cancel', 'plain')}</div>`, { caption: 'Your check, each time' }),
    () => welcome(`<div class="ph-hero"><span class="ph-ring"><span class="svc-icon">${ic('server', 34)}</span></span><h2>Say yes on Home server</h2><p>Check that it shows the same code.</p><div class="ph-pin num">${[...'4719'].map((n) => `<b>${n}</b>`).join('')}</div></div><div class="ph-foot">${btn('Stop Waiting', 'secondary')}</div>`, { caption: 'Waiting for the OK' }),
    () => page('Home server', `<div class="ph-device">${tile('server', 'finished')}<b>Online</b><span>2 chats running, version 0.1.0</span></div>`, `${group('Agents', setting('Claude Code', 'Signed in', '', { lead: tile('cloud') }), setting('Codex', 'Not signed in', btn('Sign In…'), { lead: tile('cloud') }), setting('Pi', 'Version 1.11.0. Comes with Aitvaras, for local models.', '', { lead: tile('sparkle') }))}
      ${group('Agent versions', setting('Claude Code', 'Version 2.1.0. Aitvaras’s own copy. Version 2.2.0 is available.', btn('Update'), { lead: tile('cloud') }), setting('Codex', 'Version 0.9.0. The one you installed. Downloading the new version…', '', { lead: tile('cloud') }))}
      ${group('Model servers', setting('Ollama', 'Ollama, 4 models', ic('chevronRight', 14, 'dim'), { lead: tile('chip') }), setting('Workshop', 'LM Studio, 2 models. Counts as cloud.', ic('chevronRight', 14, 'dim'), { lead: tile('server') }), setting('Add server', '', ic('chevronRight', 14, 'dim'), { lead: tile('plus') }))}
      ${group('Web search', setting('Brave Search', 'With your key', ic('chevronRight', 14, 'dim'), { lead: tile('globe') }))}
      ${group('May use Home server', setting('This phone', 'Can run chats, change settings and answer questions there.', sw(true)), setting('Mac', 'Can sync and read chat copies, but can’t run anything.', sw(false)))}
      ${group('Updates', setting('Update on its own', 'When no chat is running', sw(true)))}
      <button class="btn destructive ph-unpair">Unpair…</button>`, { caption: 'A device' }),
    () => page('This phone', '', `${group('', setting('Name', 'Phone', next()))}
      ${group('Version', setting('Aitvaras 0.4.0', 'Version 0.5.0 is available.', btn('Update to 0.5.0…', 'primary')))}
      ${group('Updates', setting('Check for updates automatically', 'Once a day', sw(true)), setting('Keep this version', '', sw(false)))}`, { caption: 'This phone', note: 'No “Update on its own”: Android asks before every installation' }),
    () => page('This phone', '', `${group('Files', setting('Receive files', 'From your other devices. Nothing opens or runs by itself.', sw(true)), setting('garden.apk', 'From Home server, chat “Garden” · 2.1 MB · 14:05', '<i class="s-new" title="Not opened yet"></i>', { lead: tile('doc') }), setting('Report.pdf', 'From Mac · 840 KB · 9:12<br>“The version with the new chart”', '', { lead: tile('doc') }), setting('data.csv', '<span class="s-late">Home server doesn’t have enough space. · 310 MB · 8:20</span>', btn('Try Again', 'plain'), { lead: tile('doc') }))}`, { caption: 'Files from other devices', note: 'A tap opens one in the app you have for it, a long press has Save…, Share… and Delete…' }),
    () => page('This phone', '', `<div class="ph-ask"><b>Install “Garden”?</b><p>Version 1.4, app.example.garden.</p><p>From Home server, chat “Garden” · 2.1 MB.</p><p>Aitvaras hasn’t checked what this app does. Android asks you once more.</p><div class="row">${btn('Cancel', 'plain')}${btn('Install…', 'primary')}</div></div>`, { caption: 'An app package', note: 'Before Android’s own question. Without its permission the button is Open Settings' }),
    () => page('Home server', `<div class="ph-device">${tile('server', 'finished')}<b>Online</b><span>version 0.1.0</span></div>`, `${group('May use Home server', setting('This phone', 'Can sync and read chat copies, but can’t run anything.', sw(false)), `<div class="s-pad"><p>Allow this phone on Mac: Settings → Home server. So a new or hacked device can’t give itself access.</p>${btn('Ask on Mac', 'primary')}</div>`)}`, { caption: 'Not allowed yet', note: 'Names the devices that can say yes' })));

  section('phone-problems', 'When something goes wrong', 'A failed start never closes the app: the page says what is wrong and tries again. After a crash the app opens again and says so.', () => set(
    () => welcome(`<div class="ph-hero">${mark(96, true)}<h2>Aitvaras couldn’t start</h2><p>Aitvaras can’t read its data. Nothing was changed.</p><div class="s-code">file is not a database</div></div><div class="ph-foot">${btn('Try Again', 'primary')}</div>`, { caption: 'A failed start' }),
    () => welcome(`<div class="ph-hero">${mark(96)}<h2>Opening Aitvaras…</h2><div class="s-progress" role="progressbar" aria-label="Opening Aitvaras"><i></i></div></div>`, { caption: 'Trying again' }),
    () => home({ caption: 'After a crash', note: 'The error bar, above the dock. A place next to Dismiss stays free for sending a report', sheet: `<div class="ph-error glass" role="status">${ic('exclamation', 20)}<span class="grow">Aitvaras closed unexpectedly. Your chats and drafts are still here.</span>${btn('Dismiss', 'plain')}</div>` })));

  const note = (title, text, when, cls = '') => `<div class="ph-note glass ${cls}"><span class="s-app"><span class="dragon-mark" style="width:20px;height:20px"></span></span><span class="ph-text"><b>${title}</b><span>${text}</span></span><span class="ph-time num">${when}</span></div>`;
  section('phone-system', 'Notifications', 'They say which chat and what it wants, and open the card. There is no Allow button: you decide where you can see everything it covers.', () => set(
    () => phone(`<div class="ph-lock"><div class="ph-clock num">9:41</div><p>Tuesday, December 22</p>${note('Aitvaras', 'News from your devices', 'now')}</div>`, { caption: 'Lock screen', note: 'Hides the text until you unlock', cls: 'is-wall', status: true }),
    () => phone(`<div class="ph-lock is-shade">${note('Draft release notes', 'Wants to run npm run build', 'now', 'is-needs')}${note('Plan the week', 'Finished', '14 min')}${note('Usage chart for the dashboard', 'Failed: the data file is empty', '1 h')}</div>`, { caption: 'Unlocked', cls: 'is-wall', status: true })));

  section('phone-rules', 'Big text and no blur', 'At 200% text everything wraps and nothing is cut off; the bar keeps its icons. Where Android can’t blur (battery saver), glass becomes a solid surface of the same shape.', () => set(
    () => home({ caption: 'Text at 200%', cls: 'is-big', body: `${folder('Website', 'globe', [chatRow('sync'), chatRow('notes')], { running: 1, waiting: 1 })}` }),
    () => start('aitvaras', { caption: 'Start page at 200%', cls: 'is-big' }),
    () => chat(samples.notes, askRun, { caption: 'Card at 200%', cls: 'is-big' }),
    () => chat(samples.sync, bodies.sync(), { caption: 'Without blur', cls: 'is-solid', attrs: 'data-running' })));

  const homeScreen = `<div class="ph-apps">${'<i></i>'.repeat(16)}</div>`;
  section('phone-later', 'Later: meetings, talking, from anywhere', 'All of these start from the same button. The quick field also opens over any other app, from Android’s assistant gesture or a tile in the quick settings, as the shortcut does on the Mac.', () => set(
    () => start('aitvaras', { caption: 'Meeting', sheetHtml: sheets.meeting() }),
    () => start('aitvaras', { caption: 'Talk', sheetHtml: sheets.talk() }),
    () => phone(`${homeScreen}<div class="ph-quick glass">${ember(26)}<span>Water the tomatoes tonight<i class="ph-caret"></i></span><span class="ph-send">${ic('arrowUp', 22)}</span></div>${keyboard()}`, { caption: 'From anywhere', note: 'One line to Aitvaras, then back to what you were doing', cls: 'is-wall', status: true, attrs: 'data-keys' })));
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
const clear = (screen) => { screen.querySelector('.ph-editor').textContent = ''; typed(screen); blur(screen); };
const scrollDown = (screen) => { const s = screen.querySelector('.ph-front .ph-scroll'); if (s) s.scrollTo({ top: s.scrollHeight }); };

const setTo = (screen, to) => {
  const page = screen.querySelector('.ph-startpage');
  page.dataset.dest = to;
  screen.dataset.to = to === 'aitvaras' ? to : 'project';
  screen.querySelector('.ph-editor').dataset.placeholder = to === 'aitvaras' ? 'Ask or find' : 'First message';
  for (const b of page.querySelectorAll('.ph-to .chip')) {
    const on = b.dataset.ph === `to:${to}`;
    b.setAttribute('aria-pressed', String(on));
    if (on) b.scrollIntoView({ block: 'nearest', inline: 'center' });
  }
  showMid(screen);
};
const showMid = (screen) => {
  const page = screen.querySelector('.ph-startpage'); const mid = page.querySelector('.ph-mid');
  const to = page.dataset.dest ?? 'aitvaras'; const q = screen.querySelector('.ph-editor').textContent.trim();
  // A project's options stay in view while its first message is written.
  const html = q && to === 'aitvaras' ? results(q) : startMid(to);
  if (mid.dataset.shown === `${to} ${q && to === 'aitvaras' ? html : ''}`) return;
  mid.dataset.shown = `${to} ${q && to === 'aitvaras' ? html : ''}`;
  mid.innerHTML = html;
  d.polish(mid);
};
const reply = (screen, doing, html, wait = 1600) => {
  const column = screen.querySelector('.ph-front .column');
  column.insertAdjacentHTML('beforeend', `<div class="ph-reply"><span class="working"><span class="spin-dot"></span><span class="w-doing">${doing}</span><span class="w-timer">0:01</span></span></div>`);
  screen.toggleAttribute('data-running', true);
  scrollDown(screen);
  const box = column.lastElementChild;
  setTimeout(() => { if (box.isConnected && screen.hasAttribute('data-running')) finish(screen, box, html); }, wait);
};
const isAi = (screen) => !!screen.querySelector('.ph-front .is-ai');
const openAitvaras = (screen, body = aiBodies.earlier()) => {
  screen.removeAttribute('data-running');
  screen.dataset.to = 'aitvaras';
  screen.querySelector('.ph-editor').dataset.placeholder = 'Ask Aitvaras';
  open(screen, aiChat(body));
  scrollDown(screen);
};
const withoutUser = (html) => html.slice(html.indexOf('</div></div>') + 12);
const ask = (screen, text) => {
  const known = { 'What needs me?': aiBodies.needs, 'What’s running?': aiBodies.running, 'What’s new?': aiBodies.fresh }[text];
  const project = projects.find((p) => text.toLowerCase().includes(p.toLowerCase().split(' ')[0])) ?? 'Website';
  reply(screen, 'Looking through your projects', withoutUser(known ? known() : aiBodies.delegate(esc(text), project)));
};

function send(screen) {
  const text = typed(screen);
  if (!text) return;
  const editor = screen.querySelector('.ph-editor');
  editor.textContent = '';
  typed(screen); blur(screen);
  if (screen.dataset.view === 'start') {
    const to = screen.querySelector('.ph-startpage').dataset.dest ?? 'aitvaras';
    if (to === 'aitvaras') { openAitvaras(screen); showMid(screen); } else {
      screen.querySelector('.ph-editor').dataset.placeholder = 'Message';
      open(screen, chatLayer({ title: esc(text.length > 34 ? `${text.slice(0, 32)}…` : text), glyph: 'chat', project: to, device: 'Home server', state: 'running' }, ''));
    }
  }
  screen.querySelector('.ph-front .column').insertAdjacentHTML('beforeend', user(esc(text)));
  if (isAi(screen)) ask(screen, text);
  else reply(screen, 'Reading the project', `${finished('Read 3 files', '0:04')}<p>Done. This is a sample answer, so nothing was changed.</p>`, 3600);
}
function finish(screen, reply, html) {
  reply.innerHTML = html;
  d.polish(reply);
  screen.removeAttribute('data-running');
  scrollDown(screen);
}

const actions = {
  tab: (screen, id) => { clear(screen); screen.dataset.view = 'home'; screen.dataset.place = id; },
  open: (screen, id) => {
    clear(screen);
    const c = samples[id];
    const body = bodies[id]?.() ?? `${user('Can you take care of this?')}<p>${c.doing}.</p>`;
    screen.toggleAttribute('data-running', c.state === 'running');
    screen.dataset.to = 'project';
    screen.querySelector('.ph-editor').dataset.placeholder = 'Message';
    open(screen, chatLayer(c, body));
    scrollDown(screen);
  },
  // The start page, on Aitvaras or on a project (its "+").
  new: (screen, project) => { screen.removeAttribute('data-running'); setTo(screen, project || 'aitvaras'); screen.dataset.view = 'start'; },
  to: (screen, to) => { const e = screen.querySelector('.ph-editor'); if (matches(e.textContent).length) { e.textContent = ''; typed(screen); } setTo(screen, to); },
  aitvaras: (screen) => { closeSheet(screen); openAitvaras(screen); },
  ask: (screen, text) => {
    closeSheet(screen);
    if (!isAi(screen) || screen.dataset.view !== 'chat') openAitvaras(screen);
    screen.querySelector('.ph-front .column').insertAdjacentHTML('beforeend', user(text));
    ask(screen, text);
  },
  back: (screen) => { clear(screen); screen.dataset.view = 'home'; },
  home: (screen) => { clear(screen); screen.dataset.view = 'home'; },
  search: (screen) => { clear(screen); screen.dataset.view = 'find'; },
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
    // The same card can also be in another place; it is answered there too.
    const same = [...c.classList].find((x) => x.startsWith('ask-'));
    for (const other of same ? screen.querySelectorAll(`.card.${same}`) : [c]) other.replaceWith(line.firstElementChild.cloneNode(true));
    if (!same) return;
    for (const x of screen.querySelectorAll('.ph-tab .wait-count, .ph-ai .wait-count, .count-chip:has(.needs-dot)')) {
      const left = parseInt(x.textContent, 10) - 1;
      if (left > 0) [...x.childNodes].filter((n) => /\d/.test(n.textContent)).at(-1).textContent = left; else x.remove();
    }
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
    screen.querySelector('.ph-mode-in').outerHTML = modeInModel(id);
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
    else if (e.target.closest('.ph-chat, .ph-startpage')) blur(screen);
  });
  root.addEventListener('focusin', (e) => {
    if (e.target.matches('.is-live .ph-editor')) e.target.closest('.ph-screen').toggleAttribute('data-compose', true);
  });
  root.addEventListener('input', (e) => { if (!e.target.matches('.is-live .ph-editor')) return; const screen = e.target.closest('.ph-screen'); typed(screen); if (screen.dataset.view === 'start') showMid(screen); });
  root.addEventListener('pointerdown', (e) => {
    const screen = e.target.closest('.ph-screen.is-live');
    if (!screen) return;
    const row = e.target.closest('[data-menu]');
    held = false;
    if (row) hold = setTimeout(() => { held = true; openSheet(screen, 'menu', row.dataset.menu); }, 450);
    const front = e.target.closest('.ph-front .ph-chat');
    // What scrolls sideways and what is typed in keep their own drags (android.md, "Gestures").
    let own = e.target.closest('input, textarea, [contenteditable]');
    for (let el = e.target; front && !own && el !== front; el = el.parentElement) if (el.scrollWidth > el.clientWidth && ['auto', 'scroll'].includes(getComputedStyle(el).overflowX)) own = el;
    if (front && !own) drag = { screen, front, x: e.clientX, y: e.clientY, by: 0, on: false };
  });
  root.addEventListener('pointermove', (e) => {
    if (!drag) return;
    if (!drag.on && Math.abs(e.clientY - drag.y) > 8) { drag = null; return; }
    if (!drag.on && e.clientX - drag.x < 16) return;
    if (!drag.on) { drag.on = true; drag.x = e.clientX; }
    drag.by = Math.max(0, e.clientX - drag.x);
    drag.front.style.transition = 'none';
    drag.front.style.transform = `translateX(${drag.by}px)`;
  });
  const up = () => {
    clearTimeout(hold);
    if (!drag?.on) { drag = null; return; }
    drag.front.style.transition = ''; drag.front.style.transform = '';
    held = true; // a swipe that started on a button doesn't press it
    if (drag.by > drag.front.clientWidth / 3) actions.back(drag.screen);
    drag = null;
  };
  root.addEventListener('pointerup', up);
  root.addEventListener('pointercancel', up);
  root.addEventListener('contextmenu', (e) => { if (e.target.closest('.is-live [data-menu]')) e.preventDefault(); });
}
