// The catalog's screens and cards beyond the first components: everything
// that exists in the core or the Mac app, or that the first build adds next.
// Sample content is fictional. Specs: design/components/*.md; the list of
// every screen with its spec is the "Every screen" section.

import { allow, card, cardsView, command, waitingBar, waitingCard } from './cards.js';

// The catalog's navigation, in reading order.
export const navGroups = [
  ['Start here', ['inventory']],
  ['Starting up', ['launch', 'empty']],
  ['Window', ['shell', 'rows', 'subchats', 'header', 'notices']],
  ['Chat', ['transcript', 'messages', 'composer', 'composer-states', 'attachments', 'cards', 'any-chat', 'activity', 'terminal-panel']],
  ['Work', ['changes', 'moving', 'folders']],
  ['Pages', ['activity-page', 'memory', 'project']],
  ['Settings', ['settings', 'signin']],
  ['Foundations', ['palette', 'radii', 'buttons', 'states', 'glyphs', 'brand', 'appicon']],
  ['After the first build', ['aitvaras']],
];

const ui = { page: 'mac', changes: 'diff', launch: 'update', move: 'sheet', terminal: 'runs' };
let d; // the catalog's helpers, set by addSurfaces

// A press on something marked data-ui="key:value" switches that sample.
// Returns the section to redraw.
export function surfaceClick(e) {
  const el = e.target.closest('[data-ui]');
  if (!el) return null;
  const [key, value] = el.dataset.ui.split(':');
  ui[key] = value;
  return el.closest('section')?.id ?? null;
}

// ---------- building blocks ----------

const ic = (name, size = 15, cls = '') => d.icon(name, { size, cls });
const btn = (label, kind = 'secondary', { size = 'sm', disabled = false, title = '' } = {}) => `<button class="btn ${kind} ${size}" ${disabled ? 'disabled' : ''} ${title ? `title="${title}"` : ''}>${label}</button>`;
const popup = (label) => `<span class="s-popup"><span>${label}</span>${ic('chevronsUpDown', 12, 'dim')}</span>`;
const field = (value, placeholder = '', cls = '') => `<span class="s-field ${cls}">${value || `<span class="ph">${placeholder}</span>`}</span>`;
const sw = (on, { off = false } = {}) => `<span class="switch ${on ? 'on' : ''} ${off ? 'is-off' : ''}"></span>`;
const seg = (options, on) => `<div class="seg">${options.map((o, i) => `<button aria-pressed="${i === on}">${o}</button>`).join('')}</div>`;
const uiSeg = (key, options) => `<div class="seg">${options.map(([v, l]) => `<button data-ui="${key}:${v}" aria-pressed="${ui[key] === v}">${l}</button>`).join('')}</div>`;
const row = (label, hint = '', control = '', { lead = '', off = false, cls = '' } = {}) => `<div class="setting ${off ? 'is-off' : ''} ${cls}">${lead}<div class="text">${label}${hint ? `<div class="hint">${hint}</div>` : ''}</div>${control}</div>`;
const group = (title, ...rows) => `${title ? `<div class="group-title">${title}</div>` : ''}<div class="group">${rows.join('')}</div>`;
const tile = (name) => `<span class="svc-icon">${ic(name)}</span>`;
const menu = (items, { width = 250 } = {}) => `<div class="s-menu glass" style="width:${width}px">${items.map((i) => {
  if (i === '-') return '<hr>';
  if (typeof i === 'string') return `<div class="s-menu-title">${i}</div>`;
  return `<div class="s-item ${i.on ? 'on' : ''} ${i.off ? 'is-off' : ''} ${i.hover ? 'hover' : ''} ${i.danger ? 'danger' : ''}"><span class="s-check">${i.on ? ic('check', 13) : ''}</span>${i.icon ? ic(i.icon, 14) : ''}<span class="text">${i.label}${i.hint ? `<span class="hint">${i.hint}</span>` : ''}</span>${i.end ? `<span class="end">${i.end}</span>` : ''}</div>`;
}).join('')}</div>`;
const sheet = (title, body, actions, { width = 480, sub = '', left = '' } = {}) => `<div class="s-stage"><div class="s-sheet" style="width:${width}px"><h3>${title}</h3>${sub ? `<p class="s-sub">${sub}</p>` : ''}${body}<div class="s-actions">${left}<span class="grow"></span>${actions}</div></div></div>`;
const dialog = (title, text, actions, iconHtml = '') => `<div class="s-dialog">${iconHtml}<h3>${title}</h3><p>${text}</p><div class="s-actions">${actions}</div></div>`;
const bar = (name, text, actions = '', cls = '') => `<div class="s-bar ${cls}">${ic(name, 15)}<span class="text">${text}</span>${actions}</div>`;
const resolved = (text, name = 'check') => `<div class="card resolved"><div class="resolution">${ic(name, 14)}${text}</div></div>`;
const warn = (text) => `<div class="s-warn">${ic('shieldAlert', 13)}${text}</div>`;
const lbl = (text) => `<div class="label s-lbl">${text}</div>`;
const badge = (kind) => d.badgeHtml(kind);
const traffic = '<div class="traffic"><span></span><span></span><span></span></div>';
const mark = (px, { gray = false } = {}) => `<div class="dragon-mark" style="width:${px}px;height:${px}px;${gray ? 'filter:grayscale(1);opacity:.5' : ''}"></div>`;

// The main window around a page: the first build's sidebar (no Aitvaras
// button yet) and any content.
const mainWindow = (content, { height = 560, rows = null, notice = '', waiting = 1, page = '' } = {}) => `
  <div class="window s-main" style="--backdrop: var(--backdrop-${d.state.backdrop});height:${height}px">
    <div class="backdrop"></div>
    <div class="sidebar-area">${d.sidebar({ first: true, rows, notice, waiting, page })}</div>
    <div class="content">${content}</div>
  </div>`;
const header = (inner) => `<div class="header">${inner}</div>`;
const plainRow = (title, name, { state = null, meta = '', marks = '', dim = false, selected = false, renaming = false } = {}) => `<div class="chat-row ${state === 'needs' ? 'needs-row' : ''} ${selected ? 'selected' : ''} ${dim ? 's-dim' : ''}">${d.glyph(name, state)}${renaming ? `<span class="s-field grow focus">${title}</span>` : `<span class="title">${title}</span>`}${marks}${meta ? `<span class="meta">${meta}</span>` : ''}</div>`;
const rowMark = (name, title) => `<span class="s-mark" title="${title}">${ic(name, 12)}</span>`;
const folderRow = (name, { open = true, hover = false, marks = '' } = {}) => `<div class="folder-head ${hover ? 's-hover' : ''}">${d.glyph('globe')}<span>${name}</span>${marks}${hover ? `<span class="s-tools"><button class="btn plain icon-only sm" title="Project options">${ic('ellipsis', 14)}</button><button class="btn plain icon-only sm" title="Project settings">${ic('settings', 14)}</button><button class="btn plain icon-only sm" title="New chat in ${name}">${ic('compose', 14)}</button></span>` : ''}${d.icon(open ? 'chevronDown' : 'chevronRight', { size: 14, cls: 'chev agg' })}</div>`;
const sideBox = (inner) => `<div class="window s-sidebox"><div class="backdrop"></div><div class="sidebar-area" style="width:auto"><div class="sidebar" style="padding:8px">${inner}</div></div></div>`;

// ---------- starting up ----------

const launchWindow = (inner) => `<div class="s-launch-stage"><div class="s-launch"><div class="backdrop" style="--backdrop:var(--backdrop-${d.state.backdrop})"></div><div class="s-launch-body">${inner}</div></div></div>`;
const progress = '<div class="s-progress" role="progressbar" aria-label="Updating your data"><i></i></div>';
const launchViews = {
  update: () => launchWindow(`${mark(64)}<h3>Updating your data…</h3>${progress}<p>Aitvaras saves a copy first. This can take a minute.</p>`),
  again: () => launchWindow(`${mark(64)}<h3>Opening Aitvaras…</h3>${progress}`),
  failed: () => launchWindow(`${mark(64, { gray: true })}<h3>Aitvaras couldn’t update your data</h3><p>It was restored from the copy saved before the update, so nothing is lost.</p><div class="s-code">duplicate column name: title</div>${btn('Show Backups in Finder')}<div class="s-actions">${btn('Quit', 'secondary', { size: '' })}${btn('Try Again', 'primary', { size: '' })}</div>`),
  newer: () => launchWindow(`${mark(64, { gray: true })}<h3>Your data is from a newer version</h3><p>Install that version or a later one to open it. Nothing was changed.</p><div class="s-actions">${btn('Quit', 'primary', { size: '' })}</div>`),
  running: () => launchWindow(`${mark(64, { gray: true })}<h3>Aitvaras is open already</h3><p>Switch to it, or quit it first.</p><div class="s-actions">${btn('Quit', 'secondary', { size: '' })}${btn('Try Again', 'primary', { size: '' })}</div>`),
  space: () => launchWindow(`${mark(64, { gray: true })}<h3>Aitvaras couldn’t back up your data</h3><p>There isn’t enough free space to do that before updating it. Free up some space, then try again. Nothing was changed.</p><div class="s-actions">${btn('Quit', 'secondary', { size: '' })}${btn('Try Again', 'primary', { size: '' })}</div>`),
  other: () => launchWindow(`${mark(64, { gray: true })}<h3>Aitvaras couldn’t start</h3><p>Aitvaras can’t read its data. Nothing was changed.</p><div class="s-code">file is not a database</div><div class="s-actions">${btn('Quit', 'secondary', { size: '' })}${btn('Try Again', 'primary', { size: '' })}</div>`),
};

// ---------- settings ----------

const device = (name, glyphName, state) => `<span class="glyph">${ic(glyphName)}${badge(state)}</span>${name}`;
const navItem = (id, inner, cls = '') => `<div class="item ${ui.page === id ? 'active' : ''} ${cls}" data-ui="page:${id}">${inner}</div>`;
const settingsNav = () => `<nav>${traffic}<span class="s-field s-search">${ic('search', 13)}<span class="ph">Search</span></span>
  <div class="s-nav-title">All devices</div>
  ${navItem('chats', `${ic('chat')}Chats`)}${navItem('mcp', `${ic('sparkle')}MCP servers`)}${navItem('permissions', `${ic('shield')}Permissions`)}
  <div class="s-nav-title">Devices</div>
  ${navItem('mac', device('This Mac', 'laptop', 'finished'))}${navItem('look', `${ic('sun')}Appearance`, 'sub')}${navItem('server', device('Home server', 'server', 'running'))}${navItem('phone', device('Phone', 'phone', 'stopped'))}
  ${navItem('add', `${ic('plus')}Add device`)}</nav>`;
const agents = (offline = false) => group('Agents',
  row('Claude Code', 'Signed in', '', { lead: tile('cloud'), off: offline }),
  row('Codex', 'Not signed in', btn('Sign In…', 'secondary', { disabled: offline }), { lead: tile('cloud'), off: offline }),
  row('Pi', 'Version 1.11.0. Comes with Aitvaras, for local models.', offline ? '' : btn('Licenses…'), { lead: tile('sparkle'), off: offline }));
// Each row in one of the ways it can stand; the words are the core's.
const versions = (codex) => group('Agent versions',
  row('Claude Code', 'Version 2.1.0. Aitvaras’s own copy. Version 2.2.0 is available.', btn('Update') + btn('•••', 'plain'), { lead: tile('cloud') }),
  codex || row('Codex', 'Version 0.9.0. The one you installed. Up to date.', '', { lead: tile('cloud') }));
const modelServers = () => group('Model servers',
  row('Ollama', 'Ollama, 4 models, http://127.0.0.1:11434', btn('•••', 'plain'), { lead: tile('chip') }),
  row('Workshop', 'LM Studio, 2 models, http://192.0.2.10:1234. Counts as cloud until you say it’s yours.', btn('My Own Machine…') + btn('•••', 'plain'), { lead: tile('server') }),
  row('Attic', 'Can’t be reached, http://192.0.2.11:8080', btn('•••', 'plain'), { lead: tile('server') }),
  row('Another server', 'Ollama, LM Studio, llama.cpp or another one with an OpenAI-compatible address', btn('Add Server…')));
const webSearch = () => group('Web search',
  row('Brave Search', 'With your key', btn('•••', 'plain'), { lead: tile('globe') }));
// Files between devices (devices-and-sign-in.md): what waits for the device, then what arrived.
const receiveFiles = () => row('Receive files', 'From your other devices. Nothing opens or runs by itself.', sw(true));
const files = () => group('Files', receiveFiles(),
  row('Report.pdf <i class="s-new" title="Not opened yet"></i>', 'From Home server, chat “Garden” · 2.1 MB · 14:05<br>“The version with the new chart”', btn('Open') + btn(ic('ellipsis', 14), 'plain'), { lead: tile('doc') }),
  row('plan.png', 'From Phone · 840 KB · Dec 28, 2026, 9:12', btn('Open') + btn(ic('ellipsis', 14), 'plain'), { lead: tile('doc') }));
const serverFiles = () => group('Files', receiveFiles(), row('Send a file to Home server', '', btn('Send File…')),
  row('data.csv', '<span class="s-late">Home server doesn’t have enough space. · 310 MB · 13:20</span>', btn('Try Again') + btn(ic('ellipsis', 14), 'plain'), { lead: tile('doc') }));

const settingsPages = {
  chats: () => `<h3>Chats</h3>
    ${group('New chats start with', row('Model', 'A project you’ve used before starts with its last choice', popup('Claude, Opus, Medium')), row('Mode', '', popup('Auto')))}
    ${group('While a chat runs', row('Full access ends after', 'Then the chat goes back to its earlier mode', popup('60 minutes')), row('Continue when a usage limit resets', 'Once, for a chat the limit stopped', sw(true)))}`,
  mcp: () => `<h3>MCP servers</h3><p class="s-sub">Set a server up once; every agent on every device can use it.</p>
    ${group('', row('Issue tracker', 'https://mcp.example.com/mcp<br>On in 2 projects', `<span class="s-next" data-ui="page:mcp-one">${ic('chevronRight', 14, 'dim')}</span>`, { lead: tile('globe') }),
      row('Calendar', 'calendar-mcp --read-only<br>On in all projects', `<span class="s-next" data-ui="page:mcp-one">${ic('chevronRight', 14, 'dim')}</span>`, { lead: tile('calendar') }),
      row('Photo library', 'http://192.0.2.20/mcp<br>Off everywhere', `<span class="s-next" data-ui="page:mcp-one">${ic('chevronRight', 14, 'dim')}</span>`, { lead: tile('image') }))}
    <div class="row"><button class="btn secondary sm" data-ui="page:mcp-add">Add server…</button><span class="label">or ask an agent to set one up</span></div>`,
  'mcp-one': () => `<button class="btn plain sm s-back" data-ui="page:mcp">${ic('chevronLeft', 14)}MCP servers</button><h3>Issue tracker</h3>
    ${group('Server', row('https://mcp.example.com/mcp', 'Web address', btn('Edit…')), row('Authorization', 'Each device keeps its own, and never shows it', btn('Replace…')), row('Key', 'None yet. Only for a server that asks for one. Shown instead of Authorization while it has no key', btn('Add Key…')), row('On this Mac', 'Connected, 3 tools', btn('Check Again')))}
    ${group('Projects', row('Garden planner', '', sw(true)), row('Website', '', sw(false)))}
    ${group('Tools', row('close_issue', '', popup('Critical')), row('create_issue', 'The server changed it since you set this', popup('Changes')), row('find_issues', '', popup('Reads')))}
    <p class="label">Ask runs reads by itself. Auto also runs changes. Critical tools always ask, except in Full access.</p>
    ${btn('Remove Server…', 'destructive')}`,
  'mcp-add': () => `<h3>MCP servers</h3>${sheet('Add a server', `<div class="s-form"><span>Name</span>${field('Issue tracker')}<span>Kind</span>${seg(['Web address', 'Command'], 0)}<span>Address</span>${field('https://mcp.example.com')}<span>Header</span><span class="row" style="gap:6px;flex-wrap:nowrap">${field('Authorization')}${field('•••••••••••')}</span><span>Projects</span>${popup('All projects')}</div><div class="label" style="margin-top:8px">Secret values go to the Keychain. Agents never see them.</div>`, btn('Cancel', 'secondary', { size: '' }).replace('<button', '<button data-ui="page:mcp"') + btn('Add Server', 'primary', { size: '' }), { width: 440 })}`,
  permissions: () => `<h3>Permissions</h3><p class="s-sub">What you allowed for good. Removing one means you’re asked again.</p>
    ${group('Website', row('Claude Code: Bash', 'Allowed 3 days ago', btn('Remove', 'plain')), row('Issue tracker: create_issue', 'Allowed 2 weeks ago', btn('Remove', 'plain')))}
    ${group('Garden planner', row('Codex: shell', 'Allowed yesterday', btn('Remove', 'plain')), row('<code>npm test</code>', 'For chats on Pi, in /home/user/garden', btn('Remove', 'plain')))}
    <p class="label">An allowed command can still do anything the sandbox allows: the agent can change the files it runs.</p>
    ${btn('Allow Command…')}`,
  mac: () => `<h3>This Mac</h3>
    ${group('Name', row('Name', 'What your other devices call it. Empty: its name in the system settings.', field('Studio Mac')))}
    ${group('', row('Aitvaras 1.4 is ready', 'You have 1.3', btn('Update', 'primary')), row('Update on its own', 'When no chat is running', sw(false)))}
    ${agents()}
    ${versions()}
    ${modelServers()}
    ${webSearch()}
    ${files()}
    ${group('Notifications', row('When a chat needs you', '', sw(true)))}
    ${group('May use this Mac', row('Phone', 'Can sync and read chat copies, but can’t run anything.', seg(['Always', 'Never'], 1)))}
    ${group('Network', row('Reachable on', '', popup('All networks')))}
    ${group('Activity', row('Clear entries older than', '', popup('90 days') + btn('Clear…')))}`,
  look: () => `<h3>Appearance</h3>
    ${group('', row('Light or dark', 'The sun and moon in the sidebar switch it too (⇧⌘L)', seg(['Match system', 'Light', 'Dark'], 0)),
      row('Sidebar color', '', `<div class="presets">${['dusk', 'ember', 'sea', 'moss', 'graphite'].map((b) => `<span class="p ${b === d.state.backdrop ? 'on' : ''}" data-b="${b}" title="${b}" style="background:linear-gradient(135deg, var(--backdrop-${b}))"></span>`).join('')}</div>${btn('Custom…')}`),
      row('Chat text size', '⌘+ and ⌘−', popup('13 pt')),
      row('Play animations even with Reduce Motion', '', sw(false)))}`,
  server: () => `<h3>Home server</h3><p class="s-sub">Online, aitvarasd 1.3, 2 chats running</p>
    ${group('', row('Version 1.4 is ready', 'Chats there stop for a moment', btn('Update', 'primary')))}
    ${agents()}
    ${versions(row('Codex', 'Version 0.9.0. Aitvaras’s own copy. The update didn’t work. Not enough space on the disk.', btn('Try Again'), { lead: tile('cloud') }))}
    ${modelServers()}
    ${webSearch()}
    ${serverFiles()}
    ${group('May use Home server', row('This Mac', 'Can sync and read chat copies, but can’t run anything.', seg(['Always', 'Never'], 1), { off: true }), `<div class="s-pad"><p>Allow this Mac on Phone: Settings → Home server. So a new or hacked device can’t give itself access.</p>${btn('Ask on Phone', 'primary')}</div>`, row('Phone', 'Can run chats, change settings and answer questions there.', seg(['Always', 'Never'], 0)))}
    ${group('Network', row('Reachable on', '', popup('Chosen addresses')), row('Port', '', field('4242', '', 'short')))}
    ${group('Activity', row('Clear entries older than', '', popup('90 days') + btn('Clear…')))}
    ${btn('Unpair…', 'destructive')}`,
  phone: () => `<h3>Phone</h3>${bar('cloud', 'Phone is offline since yesterday. Its settings can be changed when it’s back.')}
    ${group('Notifications', row('When a chat needs you', '', sw(true, { off: true }), { off: true }))}
    ${btn('Unpair…', 'destructive')}`,
  add: () => `<h3>Add device</h3>
    ${group('Pair a device or server', `<div class="s-pad"><p>Paste the link the other device shows. On a server, <code>aitvarasd pair</code> prints one.</p><div class="row" style="flex-wrap:nowrap;gap:8px">${field('', 'aitvaras://pair/…', 'grow')}${btn('Pair', 'primary', { size: '', disabled: true })}</div></div>`)}
    ${group('Or show a link on this Mac', `<div class="s-pad row" style="flex-wrap:nowrap;gap:16px"><span class="s-qr"></span><div><p>Scan the code with the new device, or copy the link. It works once, for 10 minutes.</p><div class="row" style="gap:8px">${btn('Copy Link')}<span class="label num">9:42 left</span></div></div></div>`)}`,
  search: () => '',
};
const settingsWindow = (page = ui.page) => {
  const keep = ui.page; ui.page = page;
  const out = `<div class="settings" style="--backdrop: var(--backdrop-${d.state.backdrop})">${settingsNav()}<div class="page-body">${settingsPages[page]()}</div></div>`;
  ui.page = keep;
  return out;
};

// ---------- terminal panel ----------

const termPanel = () => {
  const states = {
    asks: { head: [ic('shieldAlert', 15), 'Run this command?'], cmd: 'sudo rm -rf /opt/website-cache', risk: 'Admin rights, Deletes files, Works outside the project folder', out: '', foot: btn('Cancel') + btn('Run', 'primary'), cls: 'bad' },
    runs: { head: ['<span class="spin-dot"></span>', 'Running'], time: '0:08', cmd: 'npm create website', out: '<div>Need to install the following packages:</div><div>create-website@2.1.0</div><div>Ok to proceed? (y) <span class="s-caret"></span></div>', foot: btn('Send to Chat', 'plain') + btn('Stop') },
    ended: { head: [ic('exclamation', 15), 'Ended with code 1'], cmd: 'npm test', out: '<div class="ok">✓ renders the start page</div><div class="bad">✗ saves the form</div><div class="dim">1 passed, 1 failed</div>', foot: btn('Run Again') + btn('Send to Chat', 'primary') },
    away: { head: [ic('wifiOff', 15), 'Home server can’t be reached. What runs there goes on.'], time: '2:31', cmd: 'sudo apt upgrade', out: '<div>Unpacking website-tools (2.4) …</div><div class="dim">Progress: [ 41%]</div>', foot: btn('Stop'), place: 'On Home server, in the folder website. With your rights there, outside the sandbox.' },
  };
  const s = states[ui.terminal];
  return `<aside class="s-term ${s.cls ?? ''}"><div class="s-term-head">${s.head[0]}<b>${s.head[1]}</b><span class="dim">${s.time ?? ''}</span><span class="grow"></span><button class="btn plain icon-only sm" title="Close">${ic('x', 13)}</button></div>
    <div class="terminal"><div class="cmd"><span class="prompt">$</span> ${s.cmd}</div></div><div class="s-term-place">${s.place ?? 'On this Mac, in the folder website. As you, outside the sandbox.'}</div>${s.risk ? warn(s.risk) : ''}
    ${s.out ? `<div class="terminal s-term-out">${s.out}</div>` : '<span class="grow"></span>'}<div class="s-term-foot">${s.foot}</div></aside>`;
};
const runBlock = (cmd, label = 'Run on this Mac') => `<div class="s-code-block"><div class="s-code-head">bash<span class="grow"></span>${btn(`${ic('play', 12)}${label}`, 'plain')}<button class="btn plain icon-only sm" title="Copy">${ic('copy', 13)}</button></div><pre>${cmd}</pre></div>`;
const terminalView = () => mainWindow(`${header(`${d.glyph('globe')}Set up the website<span class="grow"></span>`)}<div class="s-beside"><div class="column"><p>The project isn’t created yet. It asks a question on the way, so run it yourself:</p>${runBlock({ asks: 'sudo rm -rf /opt/website-cache', runs: 'npm create website', ended: 'npm test', away: 'sudo apt upgrade' }[ui.terminal], ui.terminal === 'runs' || ui.terminal === 'away' ? 'Show' : ui.terminal === 'ended' ? 'Run again' : 'Run on this Mac')}</div>${termPanel()}</div>`, { height: 460 });

// ---------- changes ----------

const fileRow = (path, change, { on = false, dir = '', cls = '' } = {}) => `<div class="s-file ${on ? 'on' : ''}"><span class="s-change ${cls}" title="${change}">${{ Modified: 'M', Added: 'A', New: 'N', Deleted: 'D', Conflict: '!', Renamed: 'R' }[change]}</span><span class="title">${path}<span class="dim"> ${dir}</span></span></div>`;
const diffLine = (cls, n, text) => `<div class="s-dl ${cls}"><span class="ln">${n}</span><span class="sg">${{ add: '+', del: '−' }[cls] ?? ''}</span><span>${text}</span></div>`;
const diff = `<div class="s-diff"><div class="s-diff-head">sync_test.rs<span class="dim">src/sync</span></div>
  ${diffLine('', 41, 'async fn merges_both_logs() {')}${diffLine('del', 42, '    sleep(Duration::from_millis(200)).await;')}${diffLine('add', 42, '    timeout(FIVE_SECONDS, sync.merged())')}${diffLine('add', 43, '        .await')}${diffLine('add', 44, '        .expect("the logs never merged");')}${diffLine('', 45, '    assert_eq!(log.entries().len(), 3);')}</div>`;
const changesFiles = `<div class="s-files"><div class="label s-lbl">3 files in ${'aitvaras/chat-7f3a'}</div>${fileRow('sync_test.rs', 'Modified', { on: true, dir: 'src/sync' })}${fileRow('timeout.rs', 'New', { dir: 'src/sync' })}${fileRow('ci.yml', 'Modified')}</div>`;
const changesView = () => {
  const head = header(`${d.glyph('bug')}Fix flaky sync test<span class="chip s-branch">${ic('branch', 12, 'dim')}aitvaras/chat-7f3a</span><span class="grow"></span>${seg(['Chat', 'Changes'], 1)}`);
  const commit = `<div class="s-commit">${field('Wait for the merged event in the sync test', '', 'grow')}${btn('Discard…', 'destructive', { size: '' })}${btn('Commit', 'primary', { size: '' })}</div>`;
  const after = `<div class="s-commit"><span class="grow">1 commit to push</span>${btn('Push…', 'secondary', { size: '' })}${btn('Create Pull Request…', 'primary', { size: '' })}</div>`;
  const body = {
    diff: `<div class="s-split">${changesFiles}${diff}</div>${commit}`,
    conflict: `${bar('branch', 'Two files have conflicts. Fix them or ask the agent, then commit.')}<div class="s-split"><div class="s-files"><div class="label s-lbl">Conflicts</div>${fileRow('sync.rs', 'Conflict', { on: true, dir: 'src/sync', cls: 'bad' })}${fileRow('merge.rs', 'Conflict', { dir: 'src/sync', cls: 'bad' })}<div class="label s-lbl">Other files</div>${fileRow('ci.yml', 'Modified')}</div><div class="s-diff"><div class="s-diff-head">sync.rs<span class="dim">src/sync</span></div>${diffLine('', 18, '<<<<<<< HEAD')}${diffLine('', 19, 'const WAIT: Duration = FIVE_SECONDS;')}${diffLine('', 20, '=======')}${diffLine('', 21, 'const WAIT: Duration = TEN_SECONDS;')}${diffLine('', 22, '>>>>>>> main')}</div></div><div class="s-commit">${field('', 'Message', 'grow')}${btn('Commit', 'primary', { size: '', disabled: true, title: 'Fix the conflicts first' })}</div>`,
    push: `<div class="s-split"><div class="s-empty">${ic('check', 20)}<h3>Everything is committed</h3><p>aitvaras/chat-7f3a is 1 commit ahead of origin.</p></div></div>${after}`,
    refused: `<div class="s-split"><div class="s-empty">${ic('check', 20)}<h3>Everything is committed</h3><p>main is 1 commit ahead of origin.</p></div></div><div class="s-commit"><span class="grow label">Push is off: this is the default branch.</span>${btn('Push…', 'secondary', { size: '', disabled: true })}${btn('Create Pull Request…', 'secondary', { size: '', disabled: true })}</div>`,
    clean: `<div class="s-split"><div class="s-empty">${ic('check', 20)}<h3>No changes</h3><p>Files the chat changes show up here.</p></div></div>`,
  }[ui.changes];
  return mainWindow(head + `<div class="s-page">${body}</div>`, { height: 520 });
};

// ---------- memory and activity pages ----------

const memoryRow = (text, meta, marks = '') => `<div class="s-memory"><div class="text">${text}<div class="hint">${meta}</div></div>${marks}<span class="s-tools"><button class="btn plain icon-only sm" title="More">${ic('ellipsis', 14)}</button></span></div>`;
const tag = (name, text) => `<span class="s-tag">${name ? ic(name, 11) : ''}${text}</span>`;
const memoryPage = () => mainWindow(`${header(`${ic('memory')}Memory<span class="grow"></span><span class="s-field s-search w">${ic('search', 13)}<span class="ph">Search memory</span></span>${btn('Add…', 'secondary')}`)}
  <div class="s-page s-scroll"><div class="s-col">
    <div class="row" style="gap:6px;margin-bottom:14px">${popup('Everywhere')}${popup('In use')}${popup('All kinds')}</div>
    <div class="group-title">Recent changes</div><div class="group">${memoryRow('Moved to trash: “The trip starts on May 3”', 'Plan the week, 2 hours ago', btn('Undo', 'plain'))}</div>
    <div class="group-title">Always known</div><div class="group">${memoryRow('Prefers short answers with the result first', 'From “Plan the week”, 2 days ago', tag('', 'Everywhere'))}</div>
    <div class="group-title">Memories</div><div class="group">${memoryRow('The tomatoes are sown in the first week of April', 'From “Plan the week”, yesterday', tag('folder', 'Garden planner'))}${memoryRow('Tests for the site run with npm test', 'From “Fix flaky sync test”, last week', tag('folder', 'Website'))}${memoryRow('Is allergic to peanuts', 'You added it, last month', tag('lock', 'Local models only'))}</div>
  </div></div>`, { page: 'memory' });
const activityRow = (name, tone, title, sub, time, extra = '') => `<div class="s-act"><span class="s-tile ${tone}">${ic(name, 12)}</span><div class="text">${title}<div class="hint">${sub}</div></div>${extra}<span class="label num">${time}</span></div>`;
const activityPage = () => mainWindow(`${header(`${ic('activity')}Activity<span class="grow"></span>${popup('This Mac')}<span class="s-field s-search w">${ic('search', 13)}<span class="ph">Search activity</span></span>`)}
  <div class="s-page s-scroll"><div class="s-col">
    <div class="group-title">Waiting for you</div>${card('download', 'Update this device', '<p>aitvarasd 1.3 to the newest release</p>', allow(false), { sub: 'Home server' })}
    <div class="group-title" style="margin-top:16px">Today</div><div class="group">
      ${activityRow('check', 'ok', 'Ran 14 commands', 'Claude Code, Website, without asking (Full access)', '14:32', tag('shieldAlert', '3 deleted files'))}
      ${activityRow('check', 'ok', 'Commit 3 files: “Wait for the merged event”', 'Fix flaky sync test, Website, after you allowed it once', '14:10')}
      ${activityRow('x', '', 'Push aitvaras/chat-7f3a to origin', 'Fix flaky sync test, Website, you denied it', '13:58')}
      ${activityRow('exclamation', 'bad', 'Add 3 calendar events', 'Plan the week, Garden planner, failed: the server didn’t answer', '11:05')}</div>
    <div class="group-title">Yesterday</div><div class="group">${activityRow('check', 'ok', 'Moved “Draft release notes” to Home server', 'Website, automatically', '18:20')}</div>
  </div></div>`, { page: 'activity' });

// ---------- the list of every screen ----------

const N = 'new'; const C = 'changed'; const S = 'same';
const inventory = [
  ['Starting up', [
    ['Updating your data (after an app update)', N, 'launch', 'in the app'],
    ['Already running, newer data, failed update, no space, can’t start', N, 'launch', 'in the app'],
    ['Empty states', S, 'empty', 'in the app'],
  ]],
  ['Window', [
    ['Sidebar with projects and chats', C, 'shell', 'in the app'],
    ['Row marks: copy, other device, offline, moving, kept awake', N, 'rows', 'in the app'],
    ['Archived chats, project menu, chat menu, rename, new project', N, 'rows', 'in the app'],
    ['Subchats: sidebar, strip above the composer, cards in the parent', N, 'subchats', 'in the app'],
    ['Chat header: agent, device, branch, “Outside the sandbox”, “Local models only”', N, 'header', 'in the app'],
    ['Error bar, notifications, “needs an update”, sign-in finished page', N, 'notices', 'in the app'],
  ]],
  ['Chat', [
    ['Messages being sent, waiting, or unreadable', N, 'messages', 'in the app'],
    ['Tools, commands, notes, limits, stopped turns', N, 'messages', 'in the app'],
    ['Pictures, code with Copy, math', N, 'messages', 'in the app'],
    ['Device, model and mode chips with their menus', N, 'composer', 'partly in the app'],
    ['Queue, stopped turn, copy of a chat, archived chat, context', N, 'composer-states', 'in the app'],
    ['Attachments', N, 'attachments', '#245'],
    ['Approval, plan and question cards', C, 'cards', 'in the app'],
    ['“1 chat needs you” over the open chat, and its card', N, 'any-chat', '#700'],
    ['Outside the sandbox, network, Auto reviewer, push, proposals, memory, sensitive memories', N, 'cards', 'partly in the app; #233, #224'],
    ['Activity panel', C, 'activity', '#176'],
    ['Terminal panel and Run on a suggested command', N, 'terminal-panel', 'in the app'],
  ]],
  ['Work', [
    ['Changes: files, diff, commit, push, pull request', N, 'changes', '#235'],
    ['Worktrees: missing, changed outside, kept when archiving', N, 'changes', '#235'],
    ['Moving a chat, copies of chats, catch-up note', N, 'moving', 'in the app'],
    ['Folder picker', N, 'folders', 'in the app'],
  ]],
  ['Pages', [
    ['Activity page', N, 'activity-page', 'in the app'],
    ['Memory page', N, 'memory', '#224'],
    ['Project page', N, 'project', '#232, #235'],
  ]],
  ['Settings', [
    ['Settings: chats, permissions, appearance, search', N, 'settings', '#232'],
    ['Devices: this Mac, a server, an offline phone, pairing, unpair', N, 'settings', 'in the app, moves here'],
    ['MCP servers: list, one server, add', N, 'settings', 'in the app'],
    ['Signing in an agent', N, 'signin', 'in the app'],
  ]],
];
const choices = [
  ['Starting up', 'launch', 'The database window shows the dragon on the sidebar color. A start problem uses the same window instead of a system alert.'],
  ['Waiting for you', 'shell', 'The count sits on the Activity icon until the Aitvaras button comes after the first build.'],
  ['Rename and new project', 'rows', 'Both happen right in the sidebar row instead of a pop-up.'],
  ['Changes', 'changes', 'Chat and Changes are two tabs of one chat, so the diff gets the whole width.'],
  ['Appearance', 'settings', 'Its own line under This Mac, since it only applies there.'],
  ['Worktree', 'composer', 'A chip you switch on or off, only in new chats of git projects.'],
];

// ---------- sections ----------

export function addSurfaces(helpers) {
  d = helpers;
  const { h, section, panes, icon, composer } = d;
  const two = (render) => panes(render);
  const one = (render) => panes(render, { single: true });
  const strip = (text, options) => `<div class="transcript s-strip" style="height:${options.height ?? 190}px"><div class="scroller"><div class="column"><p>${text}</p></div></div>${composer(options)}</div>`;

  section('inventory', 'Every screen', 'Everything the core and the Mac app can show, and what the first build adds next. “New” had no design before this round; “changed” differs from the last one. Press a name to jump to it.', () => h`
    <div class="s-inventory"><div class="wide"><h3>Choices for you</h3><table class="c2">${choices.map(([name, id, text]) => `<tr><td><a href="#${id}">${name}</a></td><td>${text}</td></tr>`)}</table></div>
    ${inventory.map(([title, items]) => h`<div><h3>${title}</h3><table>${items.map(([name, kind, id, where]) => `<tr><td><a href="#${id}">${name}</a></td><td><span class="s-tag ${kind}">${kind}</span></td><td class="label">${where}</td></tr>`)}</table></div>`)}</div>`);

  section('launch', 'Starting up', 'Normally the main window just opens, already filled. Only when updating your data takes longer than a second does this small window show first. There is no percentage, since nothing can tell how far it is. If starting fails, the same window says why and stays until you pick a button.', () => h`
    <div class="row" style="margin-bottom:10px">${uiSeg('launch', [['update', 'Updating'], ['failed', 'Update failed'], ['space', 'No space'], ['newer', 'Newer data'], ['running', 'Already running'], ['other', 'Can’t start'], ['again', 'Trying again']])}</div>
    ${two(() => launchViews[ui.launch]())}`);

  section('rows', 'Sidebar in detail', 'The marks a chat row can carry, and the menus. Rename and New project happen in the row itself: type, Return keeps it, Escape doesn’t. The menu and + of a project show on hover.', () => two(() => h`<div class="s-duo">
    <div>${sideBox(h`<div class="project-box">${folderRow('Website', { hover: true, marks: '<span class="active-count" title="2 running">2</span>' })}
      ${plainRow('Fix flaky sync test', 'bug', { state: 'running', selected: true })}
      ${plainRow('Nightly import', 'server', { state: 'running', marks: rowMark('server', 'Runs on Home server') })}
      ${plainRow('Recipe photos', 'image', { marks: rowMark('copy', 'A copy; its device is offline'), dim: true })}
      ${plainRow('Draft release notes', 'doc', { marks: rowMark('moveTo', 'Moving to Home server') })}
      ${plainRow('Usage chart', 'chart', { state: 'stopped', marks: rowMark('cup', 'Keeping this Mac awake until 16:00') })}
      ${plainRow('Plan the trip', 'calendar', { renaming: true })}
      <div class="show-more">Show more (4)</div><div class="show-more">${icon('chevronRight', { size: 11 })}Archived (12)</div></div>
      <div class="folder-head">${icon('folderPlus', { size: 15 })}${field('', 'Project name', 'grow focus')}</div>`)}
      ${lbl('From the top: hover on a project; a chat on another device; a copy whose device is offline; moving; keeping the Mac awake; renaming; a new project.')}</div>
    <div class="s-menus">${lbl('A chat')}${menu([{ label: 'New Subchat', icon: 'compose' }, { label: 'Stop All', icon: 'stop' }, '-', { label: 'Rename', icon: 'pencil' }, { label: 'Choose Glyph…', icon: 'sparkle' }, { label: 'Move to', icon: 'moveTo', end: '›' }, { label: 'Archive', icon: 'archive' }, '-', { label: 'Delete…', icon: 'trash', danger: true }], { width: 190 })}
      ${lbl('A project')}${menu([{ label: 'New Chat', icon: 'compose' }, { label: 'Rename', icon: 'pencil' }, { label: 'Choose Icon…', icon: 'sparkle' }, { label: 'Project Settings…', icon: 'settings' }, { label: 'Show in Finder', icon: 'folder' }], { width: 190 })}
      ${lbl('A copy of a chat')}${menu([{ label: 'Continue Here', icon: 'arrowRight' }], { width: 190 })}</div>
  </div>`));

  const subFold = (open, n) => `<span class="sub-fold">${open ? '' : n}${icon(open ? 'chevronDown' : 'chevronRight', { size: 12 })}</span>`;
  const subRow = (title, glyphName, state) => `<div class="chat-row is-sub ${state === 'needs' ? 'needs-row' : ''}" title="${title}">${d.glyph(glyphName, state)}<span class="title">${title}</span></div>`;
  section('subchats', 'Subchats', 'Chats that work for another one stand below it, one step in. Folded, the parent shows the most urgent status and how many there are. In the parent, a strip above the composer follows them, and their approvals show there with their name.', () => two(() => h`<div class="stack">
    ${lbl('In the sidebar: open, then folded')}${sideBox(h`<div class="project-box">${folderRow('Website')}
      ${plainRow('Fix flaky sync test', 'bug', { state: 'running', selected: true, marks: subFold(true, 2) })}
      ${subRow('Check the migration', 'list', 'needs')}${subRow('Run the sync test 20 times', 'terminal', 'running')}
      ${plainRow('Draft release notes', 'doc')}</div>
      <div class="project-box">${folderRow('Garden planner')}
      <div class="chat-row needs-row" title="Subchat needs you: Compare seed prices">${d.glyph('calendar', 'needs')}<span class="title">Plan the week</span>${subFold(false, 2)}</div></div>`)}
    ${lbl('Above the composer of the parent')}${strip('The merge sometimes takes longer than the fixed wait.', { height: 260, strip: `<div class="s-subs"><div class="q"><b class="step">2 subchats, 1 needs you, 1 running</b>${btn('Stop All', 'plain')}<button class="btn plain icon-only sm" title="Fold">${ic('chevronDown', 13)}</button></div>${[['list', 'needs', 'Check the migration', 'Wants to run a command', '2:14'], ['terminal', 'running', 'Run the sync test 20 times', 'Run 12 of 20', '0:38']].map(([g, s, t, step, time]) => `<div class="q">${d.glyph(g, s)}<span>${t}</span><span class="step">${step}</span><span class="time">${time}</span></div>`).join('')}</div>` })}
  </div>`));

  section('header', 'Chat header', 'One line: glyph, title, then what the chat runs on in quiet text. A chat with its own worktree shows its branch. “Outside the sandbox” is in the risk color as long as it applies. “Local models only” protects the user, so it’s neutral; a press on it asks whether cloud models may read the chat. In a git project, Chat and Changes switch on the right.', () => two(() => h`<div class="stack">
    ${[[`${d.glyph('bug', 'running')}Fix flaky sync test<span class="sub">Website</span><span class="grow"></span>${seg(['Chat', 'Changes'], 0)}`, 'A chat in a git project'],
      [`${d.glyph('server', 'running')}Nightly import<span class="sub">Codex, Website, on Home server</span>`, 'On another device'],
      [`${d.glyph('doc')}Draft release notes<span class="chip s-branch">${ic('branch', 12, 'dim')}aitvaras/chat-21bc</span><span class="grow"></span><span class="chip risk s-branch">${ic('shieldAlert', 12)}Outside the sandbox</span>`, 'Its own worktree, and Full access'],
      [`${d.glyph('doc')}Ask about the lab results<span class="sub">General</span><span class="grow"></span><span class="chip s-branch">${ic('lock', 12, 'dim')}Local models only</span>`, 'Restricted: it contains something from a sensitive memory'],
      [`${d.glyph('calendar')}Plan the week<span class="sub">Garden planner, continued from <a>Plan the garden</a></span>`, 'Continued from another chat'],
      [`${d.glyph('doc')}<span class="s-field">Draft release notes</span><span class="sub">Website</span>`, 'After a click on the title: Return keeps the name, Escape doesn’t']].map(([html, l]) => h`${lbl(l)}<div class="content s-head">${header(html)}</div>`)}
  </div>`));

  section('notices', 'Errors, notifications and updates', 'An error Aitvaras can’t tie to one chat shows as a bar at the bottom until you dismiss it. A waiting update is one quiet line above the sidebar icons, never a pop-up.', () => two(() => h`<div class="stack">
    ${lbl('Error bar, over the bottom of the window')}<div class="s-stage low"><div class="s-toast glass">${ic('exclamation')}<span class="text">Home server didn’t answer. The message wasn’t sent.</span>${btn('Dismiss', 'plain')}</div></div>
    ${lbl('Above the sidebar icons: at most one, the most important')}<div class="s-duo even">${sideBox(`<div class="s-notice">${ic('download', 14)}<span class="text">Aitvaras 1.4 is ready</span>${btn('Update')}</div>`)}${sideBox(`<div class="s-notice">${ic('server', 14)}<span class="text">Home server needs an update</span>${btn('Show')}</div>`)}</div>
    ${lbl('System notification: only when a chat needs you and you aren’t looking at it. It disappears once answered.')}<div class="s-note"><span class="s-app">${d.dragon('head', 26, { fill: 'ember' })}</span><div class="text"><b>Approval needed</b><div>Fix flaky sync test: Run a command</div></div><span class="label">now</span></div>
    ${lbl('In the browser after signing in an agent')}<div class="s-browser">${mark(40)}<h3>Signed in</h3><p>You can close this tab.</p></div>
    ${lbl('Before something can’t be undone')}<div class="s-duo even"><div>${card('trash', 'Delete “Draft release notes”', '', allow(false), { tone: 'risk', sub: 'On all devices' })}</div><div>${dialog('Unpair Home server?', 'It can’t reach this Mac or your chats until you pair it again.', btn('Cancel', 'secondary', { size: '' }) + btn('Unpair', 'destructive confirm', { size: '' }))}</div><div>${dialog('Let cloud models read this chat?', 'It contains something from a sensitive memory. Cloud models may then get its text. If web access was off only because of this, it comes back. The next sensitive memory restricts the chat again.', btn('Cancel', 'secondary', { size: '' }) + btn('Allow Cloud Models', 'destructive confirm', { size: '' }))}</div></div>
  </div>`));

  // Over the open chat: the bar, then the card it opens.
  const over = (html, open) => `<div class="content s-head">${header(`${d.glyph('doc')}Draft release notes<span class="sub">Website</span>`)}<div class="any-chat ${open ? 'is-open' : ''}">${html}${strip('The notes cover the new sync and the faster start. I left out the internal changes.', { height: open ? 380 : 190 })}</div></div>`;
  section('any-chat', 'From any chat', 'When another chat needs you, a small bar says so in the one you have open. It opens the whole card on top, with the chat and the device it is from. Nothing takes the keyboard, and a card that just appeared can’t be answered for a moment, so a click meant for something else never counts.', () => two(() => h`<div class="stack">
    ${lbl('The bar, below the header')}${over(waitingBar(3))}
    ${lbl('Opened: one card after the other')}${over(waitingCard(card('terminal', 'Run a command', command('npm run build &amp;&amp; npm test'), allow(), { says: 'Build the site and run its tests' }), { chat: 'Fix flaky sync test', glyph: d.glyph('bug', 'needs'), device: 'Home server', count: '1 of 3' }), true)}
  </div>`));

  const tool = (name, title, detail, state = '', body = '') => `<div class="s-tool"><div class="line">${state === 'run' ? '<span class="spin-dot"></span>' : ic(name, 13)}<span class="t1">${title}</span><span class="t2">${detail}</span>${state === 'bad' ? '<span class="s-bad">Failed</span>' : state === 'denied' ? '<span class="label">You denied it</span>' : state === 'wait' ? '<span class="label">Waiting for you</span>' : ''}</div>${body}</div>`;
  const note = (name, text, action = '', cls = '') => `<div class="s-note-row ${cls}">${ic(name, 13)}<span>${text}</span>${action}</div>`;
  section('messages', 'Rows in a chat', 'Everything a chat can show besides messages and cards. Tools and notes stay quiet, in one line; the answer is what stands out. Claude Code’s output appears when a command ends, so a running one shows only the command.', () => two(() => h`<div class="column s-rows">
    ${lbl('Your message, read inside the running turn')}<div class="user-msg"><div>Also check the other timing tests</div><span class="label">Delivered</span></div>
    ${lbl('Your message: sending, then waiting for a device')}<div class="user-msg s-sending"><div>Also check the other timing tests</div></div><div class="user-msg queued"><div>And update the docs</div><span class="queued-note">${ic('clock', 12)}Queued, delivers when Home server is online</span></div>
    ${lbl('Progress text, quieter than the answer')}<p class="s-quiet">I’ll look at the test first.</p>
    ${lbl('Tools: done, running, waiting, failed, denied')}${tool('doc', 'Read', 'sync_test.rs')}${tool('terminal', 'Bash', 'cargo test sync', 'run')}${tool('terminal', 'Bash', 'rm -rf target', 'wait', warn('Deletes files'))}${tool('terminal', 'Bash', 'cargo test merge', 'bad', '<div class="terminal"><div class="cmd"><span class="prompt">$</span> cargo test merge</div><div>running 4 tests</div><div class="bad">test merges_both_logs ... FAILED</div></div>')}${tool('globe', 'Fetch', 'example.com', 'denied')}${tool('pencil', 'Edited 3 files', 'sync_test.rs, timeout.rs, ci.yml')}
    ${lbl('Notes')}${note('lines', 'Context compacted')}${note('moveTo', 'Caught up on 14 messages', btn('Show', 'plain'))}${note('clock', 'Started on its own, for a wake-up it scheduled')}${note('lines', 'Plan the week is also changing sync.rs')}${note('shieldAlert', 'New git hooks appeared in .githooks: pre-commit')}${note('question', 'This message can’t be shown. A newer version of Aitvaras wrote it.')}
    ${lbl('Stopped turns')}<div class="stopped-row"><span class="glyph">${ic('pause', 12)}</span>Stopped${btn('Retry', 'plain')}${btn('Continue', 'plain')}</div>
    <div class="stopped-row"><span class="glyph s-badc">${ic('exclamation', 14)}</span>Connection lost${btn('Retry', 'plain')}${btn('Continue', 'plain')}</div>
    <div class="stopped-row"><span class="glyph s-badc">${ic('exclamation', 14)}</span>Signed out of Claude${btn('Sign In…', 'plain')}</div>
    ${lbl('Pictures and code')}<div class="s-code-block"><div class="s-code-head">rust<span class="grow"></span><button class="btn plain icon-only sm" title="Copy">${ic('copy', 13)}</button></div><pre>sync.until(Event::Merged).await?;</pre></div><div class="s-picture missing">${ic('image', 18)}<span>chart.png isn’t there</span></div>
    ${lbl('A picture on another device: on its way, over 2 MB or on a metered connection, didn’t come')}<div class="s-picture away">Loading picture…</div><div class="s-picture away"><span class="link">Show Picture</span> (3.2 MB)</div><div class="s-picture away">Home server can’t be reached. <span class="link">Try Again</span></div>
    ${lbl('Scrolled up while new text arrives')}<div class="row" style="justify-content:center"><span class="s-jump glass">${ic('arrowDown', 13)}Jump to latest <span class="dim">(3 new)</span></span></div>
  </div>`));

  section('composer-states', 'Composer: menus and special states', 'What each chip opens, and what sits on or replaces the composer. The queue and a stopped turn attach to its top, so they’re where you’ll act next.', () => two(() => h`<div class="stack">
    <div class="s-menus across"><div>${lbl('Device')}${menu([{ label: 'This Mac', icon: 'laptop', on: true }, { label: 'Home server', icon: 'server', hint: 'Claude Code, Codex' }, { label: 'Phone', icon: 'phone', hint: 'Offline', off: true }], { width: 200 })}</div>
      <div>${lbl('Model')}${menu(['Claude', { label: 'Opus', on: true }, { label: 'Sonnet' }, 'Codex', { label: 'Sol' }, '-', { label: 'Effort', end: 'Medium ›' }], { width: 200 })}</div>
      <div>${lbl('Agent: what switching to each account does')}${menu([{ label: 'Claude Code', icon: 'cloud', end: '12 new' }, { label: 'Claude Code (Work)', icon: 'cloud', on: true }, { label: 'Codex', icon: 'cloud', end: 'Up to date' }, { label: 'Codex (Work)', icon: 'cloud', end: 'New here' }], { width: 256 })}</div>
      <div>${lbl('Model: local models, by server')}${menu(['Ollama', { label: 'Qwen 3 4B', on: true, end: '32k' }, { label: 'Gemma 3 12B', end: 'Not running' }, { label: 'Tiny', end: 'No tools', off: true }, 'Workshop', { label: 'Llama 8B', icon: 'cloud', end: '64k' }, 'Attic', { label: 'Can’t be reached', off: true }], { width: 230 })}</div>
      <div>${lbl('Agent: in a restricted chat')}${menu([{ label: 'Claude Code', icon: 'cloud', end: 'Local models only', off: true }, { label: 'Codex', icon: 'cloud', end: 'Local models only', off: true }, { label: 'Local models', icon: 'chip', on: true }, { label: 'New Chat', icon: 'pencil' }], { width: 256 })}</div>
      <div>${lbl('Mode')}${menu([{ label: 'Ask', icon: 'shield', hint: 'Asks before every change' }, { label: 'Auto', icon: 'sparkle', on: true, hint: 'Works alone, asks when it’s risky' }, { label: 'Full access', icon: 'shieldAlert', danger: true, hint: 'Skips routine approvals' }, { label: 'For an hour', icon: 'clock' }, { label: 'Until I turn it off', icon: 'shieldAlert' }], { width: 250 })}</div>
      <div>${lbl('Mode: on a local model, in Full access')}${menu([{ label: 'End Full access', icon: 'x' }, { label: 'Ask', icon: 'shield' }, { label: 'Auto', icon: 'sparkle', hint: 'Asks more here, such as before commands you haven’t allowed. Text it reads can mislead it.' }, { label: 'Full access', icon: 'shieldAlert', danger: true, on: true, hint: 'Only the sandbox limits it. Text it reads can mislead it.' }, { label: 'Leave the sandbox…', icon: 'shieldAlert', danger: true }], { width: 260 })}</div>
      <div>${lbl('Usage')}<div class="s-menu glass s-ctx" style="width:230px"><b>Claude usage</b>${[['5 hours', 64, 'g-elevated', 'Resets at 16:00', 40, 'Ahead of pace: at this rate the limit is reached at about 14:05'], ['Week', 13, 'g-low', 'Resets on Monday at 9:00', 43], ['Opus, week', 88, 'g-high', 'Resets on Monday at 9:00', 90]].map(([what, pct, g, when, passed, pace]) => `<div class="s-limit"><div><span>${what}</span><b>${pct}%</b></div><div class="s-pace"${pace ? ` title="${pace}"` : ''}><div class="s-meter"><i class="${g}" style="width:${pct}%"></i></div><i class="tick" style="left:calc((100% - 2px) * ${passed / 100})"></i></div><span class="label">${when}</span></div>`).join('')}</div></div>
      <div>${lbl('Context')}${`<div class="s-menu glass s-ctx" style="width:230px"><b>72% of the context used</b><div class="s-meter"><i style="width:72%"></i></div><p>Aitvaras added 4 KB since the last compaction.</p><p class="label">Breakdown not available for Claude Code.</p>${btn('Compact Now')}</div>`}</div></div>
    ${lbl('Starts by itself: what is planned, and a chat where it is off')}${strip('', { height: 190, strip: `<div class="s-queue"><div class="q"><span class="text label">Continues by itself at 14:30</span>${btn('Don’t Continue', 'plain')}</div></div>` })}${strip('', { height: 190, strip: `<div class="s-queue"><div class="q"><span class="text label">This chat doesn’t start by itself.</span>${btn('Resume', 'plain')}</div></div>` })}
    ${lbl('While a turn runs: messages wait for its end; one was sent in between')}${strip('The merge sometimes takes longer than the fixed wait.', { running: true, height: 250, strip: `<div class="s-queue"><div class="q"><span class="text">Also check the other timing tests <span class="label">Waiting for the agent’s next step</span></span>${btn('Interrupt now', 'plain')}<button class="btn plain icon-only sm" title="Edit">${ic('pencil', 13)}</button><button class="btn plain icon-only sm" title="Delete">${ic('x', 13)}</button></div><div class="q"><span class="text">And update the docs <span class="label">Sends when the turn is done</span></span>${btn('Send in between', 'plain')}${btn('Interrupt now', 'plain')}<button class="btn plain icon-only sm" title="Edit">${ic('pencil', 13)}</button><button class="btn plain icon-only sm" title="Delete">${ic('x', 13)}</button></div></div>` })}
    ${lbl('Queue after a stopped turn')}${strip('The merge sometimes takes longer than the fixed wait.', { height: 260, strip: `<div class="s-queue"><div class="label">Paused. Send one now, or send a message to go on.</div><div class="q"><span class="text">Also check the other timing tests</span>${btn('Send Now', 'plain')}<button class="btn plain icon-only sm" title="Edit">${ic('pencil', 13)}</button><button class="btn plain icon-only sm" title="Delete">${ic('x', 13)}</button></div></div>` })}
    ${lbl('Catch-up: a switch to another agent waits for the next message')}${strip('The merge sometimes takes longer than the fixed wait.', { height: 220, strip: `<div class="s-queue"><div class="label">Codex catches up on 212 messages (about 80k tokens) with your next message, more than it takes at once</div></div>` })}
    ${lbl('Catch-up over budget: the message waits for a choice')}${strip('The merge sometimes takes longer than the fixed wait.', { height: 300, strip: `<div class="s-queue"><div class="q"><span class="text">Now add the tests</span></div><div class="q"><b class="text">Codex hasn’t seen 212 messages (about 80k tokens), more than the 50k it takes at once.</b></div><div class="q"><span class="text"></span>${btn('Cancel', 'plain')}${btn('Shorten')}${btn('Send everything')}${btn('Summarize with Claude Code', 'primary')}</div></div>` })}
    ${lbl('Local models: before Full access, and before leaving the sandbox')}<div class="s-duo even"><div>${dialog('Use Full access?', 'The chat stops asking before it runs commands, edits files or uses tools. Models can follow instructions hidden in web pages, mails and files, and weaker ones do it more often. The sandbox stays on.', `<div class="stack">${btn('For an Hour', 'primary', { size: '' })}${btn('Until I Turn It Off', 'secondary', { size: '' })}${btn('Cancel', 'secondary', { size: '' })}</div>`)}</div><div>${dialog('Let this chat leave the sandbox?', 'It can then read, change and delete everything your account can on this Mac, other projects and saved logins included, and send it anywhere, without asking. This ends with Full access.', btn('Cancel', 'secondary', { size: '' }) + btn('Leave the Sandbox', 'destructive confirm', { size: '' }))}</div></div>
    ${lbl('A server the agent started runs')}${strip('The merge sometimes takes longer than the fixed wait.', { height: 220, strip: `<div class="s-queue"><div class="q"><span class="label" style="flex:1">Server on port 3000 · 4:12 · npm run dev</span>${btn('Stop', 'plain')}</div></div>` })}
    ${lbl('First local model: once per device, until Got It')}${strip('The merge sometimes takes longer than the fixed wait.', { height: 230, strip: `<div class="s-queue"><div class="q"><span class="label" style="flex:1">Models can follow instructions hidden in web pages, mails and files, and weaker ones do it more often.</span>${btn('Got It', 'plain')}</div></div>` })}
    ${lbl('Newer model: the chat keeps its own until you switch')}${strip('The merge sometimes takes longer than the fixed wait.', { height: 230, strip: `<div class="s-queue"><div class="q"><span class="label" style="flex:1">Opus 6 is available.</span>${btn('Keep Opus 5.6', 'plain')}${btn('Switch to Opus 6')}</div></div>` })}
    ${lbl('Servers the chat may work on, until End')}${strip('Why did the backup stop?', { height: 230, strip: `<div class="s-queue"><div class="q">${ic('server', 14)}<span class="label" style="flex:1">home: look and change</span>${btn('End', 'plain')}</div></div>` })}
    ${lbl('Model: a newer one this device can’t offer yet')}<div style="width:280px">${menu(['Claude Code models', { label: 'Opus 5.6', on: true, end: 'Default' }, { label: 'Sonnet 5.6' }, { label: 'Haiku 5.5' }, { label: 'Home server needs a Claude Code update for Opus 6', off: true }], { width: 280 })}</div>
    ${lbl('Usage limit reached')}${strip('The merge sometimes takes longer than the fixed wait.', { height: 300, five: 100, strip: `<div class="s-queue"><div class="q"><b class="text">Usage limit reached. It resets at 16:00.</b>${btn('Move to Home server')}${btn('Continue with…')}</div><div class="q"><span class="text">Continue then</span>${sw(true)}</div><div class="q"><span class="text">Keep this Mac awake until then</span>${sw(false)}</div></div>` })}
    ${lbl('Instead of the composer')}<div class="s-replace glass">${ic('copy')}<span class="text">A copy. Home server runs this chat and is offline.</span>${btn('Continue Here', 'primary', { size: '' })}</div>
    <div class="s-replace glass">${ic('copy')}<span class="text">A copy. Home server runs this chat.</span>${btn('Open on Home server', 'primary', { size: '' })}</div>
    <div class="s-replace glass">${ic('archive')}<span class="text">This chat is archived.</span>${btn('Unarchive', 'secondary', { size: '' })}</div>
    <div class="s-replace glass"><span class="spin-dot"></span><span class="text">Moving to Home server…</span></div>
  </div>`));

  const thumb = (name, cls = '', x = true) => `<span class="s-thumb ${cls}" title="${name}">${cls ? '' : ic('doc', 20)}${x ? `<button class="s-x" title="Remove">${ic('x', 10)}</button>` : ''}</span>`;
  const fileChip = (name, sub, x = true, bad = false) => `<span class="s-att ${bad ? 'bad' : ''}">${ic(bad ? 'exclamation' : 'doc', 18)}<span class="text">${name}<span class="hint">${sub}</span></span>${x ? `<button class="s-x" title="Remove">${ic('x', 10)}</button>` : ''}</span>`;
  section('attachments', 'Attachments', 'Paste, drop or use the paperclip. Pictures show as thumbnails, other files as a name; Space opens Quick Look. A message can be only attachments.', () => two(() => h`<div class="stack">
    ${lbl('In the composer')}${strip('Send me the screenshots.', { height: 250, text: 'The chart is cut off on the right', files: `<div class="s-files-row">${thumb('Screenshot.png', 'shot')}${thumb('Garden.jpg', 'photo')}${fileChip('planting-plan.pdf', 'PDF, 2.1 MB')}</div>` })}
    ${lbl('Too big')}${strip('Send me the recording.', { height: 250, files: `<div class="s-files-row">${thumb('Screenshot.png', 'shot')}${fileChip('recording.mov', '240 MB is too big. The limit is 100 MB.', true, true)}</div>`, text: 'Here it is' })}
    ${lbl('While you drag a file over the chat')}<div class="transcript s-strip s-drop" style="height:150px"><div class="s-drop-label">${ic('paperclip', 18)}Drop to attach</div></div>
    ${lbl('Sent')}<div class="column"><div class="user-msg s-sent"><div><div class="s-files-row">${thumb('Screenshot.png', 'shot', false)}${fileChip('planting-plan.pdf', 'PDF, 2.1 MB', false)}</div>The chart is cut off on the right</div></div></div>
    ${lbl('In a copy of a chat the files stay on their device')}<div class="column"><div class="user-msg"><div>${fileChip('Screenshot.png', 'On Home server', false)}</div></div></div>
  </div>`));

  section('terminal-panel', 'Terminal panel', 'A shell command the agent suggests has a Run button. It opens a terminal beside the chat, where the user can type. Only the user’s click starts it, and the agent sees the output only when the user sends it. A command with a warning, or a long one, needs a second click in the panel.', () => h`
    <div class="row" style="margin-bottom:10px">${uiSeg('terminal', [['asks', 'With a warning'], ['runs', 'Running'], ['ended', 'Ended'], ['away', 'Its device is away']])}</div>
    ${one(() => terminalView())}
    ${two(() => h`${lbl('On another device')}${runBlock('systemctl status website', 'Run on Home server')}${lbl('Any other code')}<div class="s-code-block"><div class="s-code-head">rust<span class="grow"></span><button class="btn plain icon-only sm" title="Copy">${ic('copy', 13)}</button></div><pre>sync.until(Event::Merged).await?;</pre></div>`)}`);
  section('changes', 'Changes and worktrees', 'A chat’s files, next to the chat. Pick a file to see its diff; commit at the bottom. Commit is the one main button until everything is committed, then Create Pull Request is. Push and pull request each show a card before anything leaves the Mac.', () => h`
    <div class="row" style="margin-bottom:10px">${uiSeg('changes', [['diff', 'Files'], ['conflict', 'Conflicts'], ['push', 'Committed'], ['refused', 'Can’t push'], ['clean', 'No changes']])}</div>
    ${one(() => changesView())}
    ${lbl('Creating a pull request: check it first')}
    ${two(() => sheet('Create a pull request', `<div class="s-form"><span>Title</span>${field('Wait for the merged event in the sync test')}<span class="top">Description</span>${field('The test waited a fixed 200 ms, which is too short on slow runners. It now waits for the event, with a 5 s timeout.', '', 'area')}<span>Into</span>${popup('main')}<span>Draft</span>${sw(true)}</div>`, btn('Cancel', 'secondary', { size: '' }) + btn('Create…', 'primary', { size: '' })))}
    ${lbl('When git and the chat disagree')}
    ${two(() => h`<div class="stack">${bar('branch', 'This chat’s worktree is gone.', btn('Recreate from Branch', 'primary'))}${bar('branch', 'The folder is on main now, not aitvaras/chat-7f3a.', btn('Use main', 'secondary'))}
      <div class="s-duo even"><div>${dialog('Discard 3 files?', 'Their changes are lost. This can’t be undone.', btn('Cancel', 'secondary', { size: '' }) + btn('Discard', 'destructive confirm', { size: '' }))}</div><div>${dialog('Archived. Its worktree stays.', 'It has files that exist nowhere else. You find it on the project page.', btn('Show', 'secondary', { size: '' }) + btn('OK', 'primary', { size: '' }))}</div></div></div>`)}`);

  section('moving', 'Moving a chat and copies', 'Move opens from the device chip. The sheet says what travels, in one line; the list is a press away. Afterwards the chat carries a note about what stayed behind.', () => two(() => h`<div class="stack">
    ${sheet('Move to Home server', `<div class="group"><div class="setting">${ic('branch')}<div class="text">Branch aitvaras/chat-7f3a moves along<div class="hint">With your 3 uncommitted files</div></div></div></div><label class="s-checkline">${sw(true)}<span>Let the agent prepare the handover<span class="hint">One more turn here, then it moves</span></span></label>`, btn('Cancel', 'secondary', { size: '' }) + btn('Prepare and Move', 'primary', { size: '' }), { width: 420 })}
    ${lbl('A linked folder that differs')}${sheet('Move to Home server', `<div class="group"><div class="setting">${ic('folder')}<div class="text">14 files differ, 3 are missing on Home server<div class="hint">The chat is told which ones</div></div>${btn('Show', 'plain')}</div></div>`, btn('Cancel', 'secondary', { size: '' }) + btn('Move Anyway', 'primary', { size: '' }), { width: 420 })}
    ${lbl('While a turn runs, the button reads “Move When This Turn Ends”. If it can’t move:')}${sheet('Can’t move to Home server', '<p>Its copy of Website has changes of its own. Commit them there first.</p>', btn('OK', 'primary', { size: '' }), { width: 420 })}
    ${lbl('In the chat afterwards')}<div class="column s-rows">${note('moveTo', 'Continued on Home server', btn('Details', 'plain'))}<div class="s-fold"><b>Stayed on This Mac</b><span>Ignored files: target/, .env</span></div></div>
    ${lbl('Copies of chats: shown in the sidebar, and the composer says whose copy it is (see “Composer: menus and special states”)')}${sideBox(plainRow('Recipe photos', 'image', { marks: rowMark('copy', 'A copy'), dim: true }) + plainRow('Nightly import', 'server', { state: 'running', marks: rowMark('server', 'Runs on Home server') }))}
  </div>`));

  section('folders', 'Folder picker', 'For a folder on another device. Folders on this Mac use the normal Open panel.', () => two(() => h`<div class="stack">${sheet('Folder for Website', `<div class="row" style="gap:6px;margin-bottom:8px;flex-wrap:nowrap"><button class="btn secondary icon-only sm" title="Up">${ic('arrowUp', 13)}</button><button class="btn secondary icon-only sm" title="Home folder">${ic('home', 13)}</button>${field('/home/user/Projects', '', 'grow')}</div>
    <div class="group s-list">${[['garden', ''], ['website', 'git'], ['recipes', 'git'], ['travel', '']].map(([n, g]) => `<div class="s-file ${n === 'website' ? 'on' : ''}">${ic('folder', 14)}<span class="title">${n}</span>${g ? tag('branch', 'git') : ''}${ic('chevronRight', 12, 'dim')}</div>`).join('')}</div><label class="s-checkline">${sw(false)}<span>Show hidden folders</span></label>`, btn('Cancel', 'secondary', { size: '' }) + btn('Use “website”', 'primary', { size: '' }), { width: 460, sub: 'On Home server', left: btn('Use Default', 'plain', { size: '' }) })}
    ${lbl('Empty')}${sheet('Folder for Website', `<div class="group s-list"><div class="s-empty small"><p>No folders here</p></div></div>`, btn('Cancel', 'secondary', { size: '' }) + btn('Use This Folder', 'primary', { size: '' }), { width: 460, sub: 'On Home server', left: btn('Use Default', 'plain', { size: '' }) })}</div>`));

  section('activity-page', 'Activity page', 'What Aitvaras did and why. Waiting approvals come first, in full. Below, one line per action; press it for the details. The menu in the header chooses whose log it is. Opens from the sidebar’s activity icon.', () => h`${one(() => activityPage())}
    ${lbl('Details of one entry, and an empty page')}${two(() => h`<div class="s-duo even"><div class="s-menu glass s-ctx"><b>Ran 14 commands</b><p>3 deleted files</p><div class="s-code">rm -rf target</div><p class="label">Claude Code, Website, Full access, 14:32 on This Mac</p></div><div class="empty">${mark(64, { gray: true })}<h3>Nothing yet</h3><p>What agents do shows up here.</p></div></div>`)}`);

  section('memory', 'Memory page', 'Everything remembered, with where it came from. Search and three filters. The ••• menu of an entry: Edit, Always Known, Local Models Only, Show History, Move to Trash.', () => h`${one(() => memoryPage())}
    ${lbl('Editing one, its history, and the trash')}${two(() => h`<div class="stack">${sheet('Edit memory', `<div class="s-form"><span class="top">Text</span>${field('The tomatoes are sown in the first week of April', '', 'area')}<span>Used in</span>${popup('Garden planner')}<span>Always known</span>${sw(false)}<span>Local models only</span>${sw(false)}</div><div class="group-title" style="margin-top:14px">History</div><div class="group">${memoryRow('Changed “second week” to “first week”', 'Claude in “Plan the week”, yesterday')}${memoryRow('Saved', 'Claude in “Plan the week”, March 2')}</div>`, btn('Cancel', 'secondary', { size: '' }) + btn('Save', 'primary', { size: '' }), { width: 460, left: btn('Move to Trash', 'destructive', { size: '' }) })}
      <div class="group-title">Trash</div><div class="group">${memoryRow('The trip starts on May 3', 'Deleted for good in 29 days', btn('Restore') + btn('Delete Now…', 'destructive'))}</div></div>`)}`);

  section('project', 'Project page', 'One page for everything about a project, in the main window. Opens from the project’s menu.', () => one(() => mainWindow(`${header(`${ic('folder')}Website`)}<div class="s-page s-scroll"><div class="s-col">
    ${group('', row('Name', '', field('Website')), row('Instructions', 'Sent to agents with every chat', btn('Edit…')))}
    ${group('Folders', row('This Mac', '~/website<br>Ready', btn('Choose…')), row('Home server', '~/Aitvaras/Projects/Website<br>Downloading', btn('Choose…')), row('Mac mini', '~/website<br>Needs sign-in. This device can’t read the project’s repository on git.example.com.', btn('Try Again') + btn('Choose…')))}
    ${group('Files and devices', row('Files', 'Each device downloads the code by itself. Unpushed work and ignored files such as .env don’t come along.', popup('Git')))}
    ${group('Chats', row('New chats start with', '', popup('Last used')), row('New chats run on', '', popup('This Mac')), row('Copies on', 'Lets other devices read these chats', popup('All devices')))}
    ${group('Worktrees', row('Folder', '~/Aitvaras/Worktrees/Website', btn('Change…')), row('aitvaras/chat-21bc', 'No chat uses it anymore', btn('Show in Finder')))}
    ${group('Builds', row('Setup command', 'Runs once in each new worktree, inside the sandbox, before the agent starts.', field('npm ci')), row('Build caches', '412 MB on this Mac', btn('Clear')), row('Build caches', '1.2 GB on Home server', btn('Clear')))}
    ${group('What agents may use', row('Skills and instructions in this folder', '4 found', btn('Show', 'plain')), row('MCP servers', 'Calendar, Issue tracker', btn('Change…')))}
  </div></div>`, { height: 960, page: 'project' })));

  section('settings', 'Settings', 'In the main window (⌘,). The sidebar says where a setting applies: to all devices, or to one. Press the pages. This Mac’s Appearance has its own line, since it would make the page too long.', () => h`
    ${panes(() => settingsWindow())}
    ${lbl('Searching')}${panes(() => h`<div class="settings" style="min-height:0;--backdrop: var(--backdrop-${d.state.backdrop})"><nav>${traffic}<span class="s-field s-search focus">${ic('search', 13)}mode</span></nav><div class="page-body">${group('', row('Mode for new chats', 'Chats', ic('chevronRight', 14, 'dim')), row('Local models only', 'Memory page', ic('chevronRight', 14, 'dim')), row('Match system, Light, Dark', 'This Mac, Appearance', ic('chevronRight', 14, 'dim')))}</div></div>`)}`);

  const login = (body, foot) => `<div class="group s-login"><div class="setting">${tile('cloud')}<div class="text">Codex<div class="hint">On Home server</div></div></div><div class="s-login-body">${body}</div><div class="ask-foot">${foot}</div></div>`;
  const big = (label, kind = 'plain', disabled = false) => btn(label, kind, { size: '', disabled });
  section('signin', 'Signing in an agent', 'Opens in the row of that agent on the device’s page, on this Mac without step 1. The site you’ll visit is named before the browser opens.', () => two(() => h`<div class="stack">
    ${lbl('1. Allow it')}${card('shield', 'Sign in Codex', '', allow(false), { sub: 'On Home server, with your account' })}
    ${lbl('2. Open the site')}${login('<div><div class="s-host">auth.example.com</div><p>Sign in there, then come back. This expires in 9 minutes.</p></div>', big('Use a Code Instead', 'plain lead') + big('Cancel', 'secondary') + big('Open in Browser', 'primary'))}
    ${lbl('With a code to type there')}${login(`<div><div class="s-host">auth.example.com</div><p>Enter this code there:</p></div><div class="s-code-well"><span class="s-devcode">WDJB-MJHT</span>${btn('Copy')}</div>`, big('Cancel', 'secondary') + big('Open in Browser', 'primary'))}
    ${lbl('With a code to paste back')}${login(`<label class="ask-option own">${ic('lock', 16)}<input placeholder="Code from the website" aria-label="Code from the website"></label>`, big('Cancel', 'secondary') + big('Continue', 'primary', true))}
    ${lbl('When it fails: a line in the row')}${bar('exclamation', 'The sign-in expired.', btn('Try Again'), 'bad')}${bar('exclamation', 'The browser couldn’t reach this Mac.', btn('Use a Code Instead'), 'bad')}
  </div>`));
}

// The whole cards section.
export const allCards = () => cardsView(ui, { lbl, resolved, memoryLines: `<div class="s-mem-lines">${[['bulb', 'Saved: The tomatoes are sown in the first week of April', 'Undo'], ['pencil', 'Changed: Answers start with the result', 'Undo'], ['trash', 'Moved to trash: The trip starts on May 3', 'Undo'], ['search', 'Recalled 3 memories', 'Show']].map(([n, t, a]) => `<div class="s-note-row">${ic(n, 13)}<span>${t}</span>${btn(a, 'plain')}</div>`).join('')}</div>` });

// Full-window references (scripts/references.mjs).
export const referenceViews = {
  settings: () => settingsWindow('mac'),
  changes: () => changesView(),
  memory: () => memoryPage(),
  activity: () => activityPage(),
  launch: () => launchViews.update(),
};
