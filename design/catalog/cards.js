// The cards in a chat that ask for something or report something. Spec:
// design/components/transcript-and-cards.md. Sample content is fictional.
import { icon } from './icons.js';

const ic = (name, size = 15, cls = '') => icon(name, { size, cls });
const btn = (label, kind = 'secondary') => `<button class="btn ${kind}">${label}</button>`;

// A command's head: what a small model says it does, or two bars while it is on
// its way (`explained: 'soon'`), and apart from it the agent's own reason.
const explainedHead = (wants, text, says) => `<span class="ask-wants">${wants}</span>${text === 'soon'
  ? '<span class="ask-soon" role="status" aria-label="Explaining this command"><i></i><i></i></span>'
  : `<b class="ask-explained">${text}</b><span>Explained by a small model, which can be wrong</span>`}${says ? `<span class="ask-says">The agent says, not checked: “${says}”</span>` : ''}`;

// Every card: a tile and a headline, what it is about, then a foot with the
// answer. `tone`: needs (waits for you), risk (and is dangerous), done, quiet.
export const card = (iconName, title, body, actions = '', { tone = 'needs', sub = '', says = '', explained = '', cls = '' } = {}) => {
  const waits = tone === 'needs' || tone === 'risk';
  return `<div class="card ask ${waits ? 'needs needs-row' : ''} ${tone === 'risk' ? 'risky' : ''} ${cls}" ${waits ? 'aria-label="Needs you"' : ''}>
    <div class="ask-head"><span class="ask-tile ${tone}">${ic(iconName, 17)}</span><div class="ask-title">${explained ? explainedHead(sub ? `${title}. ${sub}` : title, explained, says) : says ? `<span class="ask-wants">${sub ? `${title}. ${sub}` : title}</span><b>“${says}”</b><span>In the agent’s words, not checked</span>` : `<b>${title}</b>${sub ? `<span>${sub}</span>` : ''}`}</div></div>
    ${body ? `<div class="ask-body">${body}</div>` : ''}
    ${actions ? `<div class="ask-foot">${actions}</div>` : ''}</div>`;
};

export const allow = (always = true) => `${always ? btn('Always allow in this project', 'plain lead') : ''}${btn('Deny')}${btn('Allow once', 'primary')}`;
// One command on Pi: the button names what is stored, and the note says it whole.
const allowCommand = (text) => `${btn(`Always allow <code>${text}</code>`, 'plain lead')}${btn('Deny')}${btn('Allow once', 'primary')}`;
const listNote = (text) => `<div class="ask-note">${ic('list', 14)}<span>Always allow stores exactly this, for this project’s folder: <code>${text}</code><br>It can still do anything the sandbox allows: the agent can change the files it runs.</span></div>`;
export const approve = () => btn('Reject') + btn('Approve', 'primary');

// What other chats wait for, over the open one: the bar, and the card with
// the chat and the device it is from.
export const waitingBar = (chats) => `<button class="waiting-bar glass"><span class="needs-dot"></span>${chats === 1 ? '1 chat needs' : `${chats} chats need`} you</button>`;
export const waitingCard = (html, { chat, device, glyph = '', count = '' }) => `<div class="waiting-card"><div class="waiting-from">${glyph}<a>${chat}</a><span>on ${device}</span><span class="grow"></span>${count ? `<span class="count">${count}</span>${btn('Skip', 'plain')}` : ''}<button class="btn plain icon-only" title="Close" aria-label="Close">${ic('x')}</button></div>${html}</div>`;

// Mail (docs/features/accounts.md): which emails, for what and for whom.
const emails = [['Example Books', 'Your invoice for December', '30 Dec', 'invoice-dec.pdf'], ['Example Hosting', 'Invoice 2026-12', '28 Dec', '2026-12.pdf, details.csv'], ['Example Books', 'Your invoice, second order', '19 Dec'], ['Example Rail', 'Invoice for your ticket', '11 Dec'], ['Example Hosting', 'Invoice 2026-11, corrected', '2 Dec']];
const emailRow = ([from, subject, date, files], i) => `<label class="ask-option ask-mail"><input type="checkbox" ${i === 3 ? '' : 'checked'}><span class="grow"><b>${from}</b><span>${subject}</span>${files ? `<span class="ask-files">${ic('paperclip', 12)}${files}</span>` : ''}</span><time>${date}</time></label>`;
const mailWhy = (why, search) => sent([['Why, in the agent’s words, not checked', why], ...(search ? [['Searched for', search]] : [])]);
export const mailCard = (open = false) => card('mail', `Let Claude read ${open ? 11 : 12} emails?`, mailWhy('To add up what you paid in December.', '“invoice”, 1 to 31 December 2026. From 3 senders') + (open ? `<div class="ask-options ask-mails">${emails.map(emailRow).join('')}</div>` : '') + `<span class="ask-only">Only these emails, with their ${open ? 8 : 9} attachments. For more, it asks again. Other agents can read what it writes into the project.</span>`, `${btn(open ? 'Hide emails' : 'Show emails', 'plain lead')}${btn('Don’t allow')}${btn(open ? 'Allow 11' : 'Allow 12', 'primary')}`, { sub: 'Anthropic gets their content. From Apple Mail on MacBook' });
const tickRow = (name, text, on = true, end = '') => `<label class="ask-option ask-mail"><input type="checkbox" ${on ? 'checked' : ''}><span class="grow"><b>${name}</b>${text ? `<span>${text}</span>` : ''}</span>${end ? `<time>${end}</time>` : ''}</label>`;
export const mailFreeCard = (local = false) => card('mail', 'Let Claude search your mail freely?'.replace('Claude', local ? 'this chat' : 'Claude'), mailWhy('To find everything about the flat, which takes several searches.') + `<div class="ask-options">${tickRow('Work', 'alex@example.org', true, 'about 900')}${tickRow('Private', 'alex@example.net', false, 'about 3,000')}<button class="ask-option ask-mail"><span class="grow"><b>Period</b></span><time>From 1 January 2026</time>${ic('chevronDown', 13)}</button>${tickRow('Keep web access', 'GitHub and servers too. Off otherwise: a hidden instruction in an email could pass something on', false)}</div><span class="ask-only">About 900 emails with their attachments, and new ones. For this chat, until you end it or don’t use it for a day. Other agents can read what it writes into the project.</span>`, `${btn('Only selected emails', 'plain lead')}${btn('Don’t allow')}${btn(local ? 'For this chat' : 'Continue…', 'primary')}`, { sub: local ? 'Apple Mail on MacBook. The model is local, so no company gets them' : 'Apple Mail on MacBook' });
export const mailAllCard = () => card('shieldAlert', 'Let Claude read all emails in Work?', '<p class="ask-lead">From 2026 on, without asking again. Anthropic gets their content and attachments, and that can’t be undone.</p>', `<button class="btn secondary ask-first">Allow</button>${btn('Back')}${btn('Don’t allow', 'primary')}`, { tone: 'risk' });
export const mailReceiverCard = () => card('shieldAlert', 'Let OpenAI see what this chat read from your mail?', '<p class="ask-lead">This chat read 84 emails. Its messages may repeat them. This can’t be undone.</p>', `<button class="btn secondary ask-first">Allow</button>${btn('Don’t allow', 'primary')}`, { tone: 'risk', sub: 'You picked Codex for this chat' });

// A command in its terminal; what makes it risky hangs on the bottom edge.
export const command = (text, warnings = [], more = '') => `<div class="ask-cmd ${warnings.length ? 'warned' : ''}"><div class="terminal"><div class="cmd"><span class="prompt">$</span> ${text}</div></div>${more ? `<div class="ask-more">${more}</div>` : ''}${warnings.length ? caution(warnings.join(', ')) : ''}</div>`;
// Longer than three lines: the start, and the rest on a click. The warning stays.
export const longCommand = (ui, lines, warnings = []) => command((ui.showAll ? lines : lines.slice(0, 3)).join('<br>') + (ui.showAll ? '' : '…'), warnings, `<button class="btn plain sm" data-ui="showAll:${ui.showAll ? '' : 1}">${ui.showAll ? 'Show less' : `Show all ${lines.length} lines`}</button>`);
export const caution = (text) => `<div class="ask-risk">${ic('shieldAlert', 14)}<span>${text}</span></div>`;

// A change of a value reads as one thing: what it is, then old → new.
const changes = (rows) => `<div class="ask-changes">${rows.map(([what, old, now]) => `<div class="ask-change"><span>${what}</span><div><s>${old}</s>${ic('arrowRight', 13)}<b>${now}</b></div></div>`).join('')}</div>`;

// A skill's whole text; of a change also the lines that go.
const skillText = (file, lines) => `<div class="ask-sent"><div><span>${file}</span><p class="ask-skill">${lines.map(([sign, text]) => `<code class="${{ '+': 'added', '−': 'removed' }[sign] ?? ''}"><i>${sign}</i>${text}</code>`).join('')}</p></div></div><span class="label">New chats in this project use it.</span>`;

// A thing that will be added: its icon, its name and where it lives.
const thing = (iconName, name, where, extra = '') => `<div class="ask-thing"><span class="svc-icon">${ic(iconName, 17)}</span><div class="ask-title"><b>${name}</b><code>${where}</code></div>${extra}</div>`;

// What goes out in the user's name: every text whole, under where it belongs.
const sent = (texts, warnings = []) => `<div class="ask-sent">${texts.map(([where, text]) => `<div>${where ? `<span>${where}</span>` : ''}<p>${text}</p></div>`).join('')}</div>${warnings.length ? caution(warnings.join(', ')) : ''}`;

const route = (from, to) => `<div class="ask-route"><span class="chip">${ic('branch', 13, 'dim')}${from}</span>${ic('arrowRight', 14, 'dim')}<span class="chip">${to}</span></div>`;

const option = (i, on, title, text) => `<button class="ask-option ${on ? 'on' : ''}" data-ui="answer:${i}" role="radio" aria-checked="${on}"><i class="ask-radio"></i><span><b>${title}</b><span>${text}</span></span></button>`;

// A server on a card for several, with its own answer, and what makes the
// answer count for the project's later chats.
const serverRow = (name, answer) => `<div class="ask-thing"><div class="ask-title"><b>${name}</b><code>alex@${name}.example.net</code></div><span class="grow"></span><button class="chip">${answer}${ic('chevronDown', 13, 'dim')}</button></div>`;
const always = '<label class="ask-note"><input type="checkbox"><span>Always in this project</span></label>';

const picks = ['calendar', 'clock', 'mail', 'globe', 'server', 'doc'];

export const cardsView = (ui, { lbl, resolved, memoryLines }) => {
  const at = Number(ui.answer ?? 0);
  return `
  ${card('terminal', 'Run a command', command('npm run build &amp;&amp; npm test'), allow(), { explained: 'soon', says: 'Build the site and run its tests' })}
  ${card('terminal', 'Run a command', command('npm run build &amp;&amp; npm test'), allow(), { explained: 'Builds the website, then runs its tests.', says: 'Build the site and run its tests' })}
  ${card('terminal', 'Run a command', command('npm run build &amp;&amp; npm test', [], `<span>Couldn’t explain this command</span><button class="btn plain sm">Explain</button>`), allow(), { says: 'Build the site and run its tests' })}
  ${card('terminal', 'Run a command', command('npm test 2&gt;&amp;1 | tail -5') + listNote('npm test'), allowCommand('npm test'))}
  ${card('terminal', 'Run a command', command('rm -rf target &amp;&amp; git push --force', ['Deletes files', 'Rewrites git history']), allow(), { tone: 'risk', explained: 'Deletes the folder “target”, then replaces the branch on the server with this one, including its history.', says: 'Clean up and publish the branch' })}
  ${card('terminal', 'Run a command', longCommand(ui, ['ssh build.example \'cd site', 'npm ci', 'npm run build', 'npm test', 'rm -r old-site\''], ['Deletes files', 'Runs on another computer: build.example']), allow(), { tone: 'risk', says: 'Build the site where it will run' })}
  ${card('shieldAlert', 'Run a command outside the sandbox', command('npm install'), allow(false), { tone: 'risk', says: 'The tests need the network' })}
  ${card('lock', 'Use sensitive memories in this chat', '', `${btn('Deny')}${btn('Allow in this chat', 'primary')}`, { sub: 'This covers sensitive memories and chats that contain them. This chat can use the web, so something from them could end up in a search or an address. Your answer holds for this chat.' })}
  ${card('question', 'Which timeout should the test use?', `<div class="ask-options" role="radiogroup">${option(0, at === 0, '5 seconds', 'Fails fast on CI')}${option(1, at === 1, '30 seconds', 'Tolerates slow runners')}
    <label class="ask-option own">${ic('pencil', 16)}<input placeholder="Something else…" aria-label="Your own answer"></label></div>`, btn('Answer', 'primary'))}
  ${card('plan', 'Plan', '<ul class="steps"><li class="pending"><span class="mark"></span>Replace the fixed wait with the merged event</li><li class="pending"><span class="mark"></span>Add a 5 s timeout with a clear message</li><li class="pending"><span class="mark"></span>Run the test 20 times on CI</li></ul>', btn('Keep planning') + btn('Approve plan', 'primary'), { sub: '3 steps' })}
  ${card('wrench', 'Change 2 settings', changes([['Default agent', 'Local', 'Claude'], ['Effort', 'Low', 'Medium']]), approve(), { sub: 'Proposed by Claude' })}
  ${card('wrench', 'Change 2 settings', changes([['Mode for new chats', 'Ask', 'Auto'], ['Full access ends after', '60 minutes', 'Never']]) + caution('Chats could run commands without asking, for as long as they like'), approve(), { tone: 'risk', sub: 'Proposed by Claude' })}
  ${card('wrench', 'Change the skill “release-notes”?', skillText('.claude/skills/release-notes/SKILL.md', [['', '---'], ['', 'name: release-notes'], ['', 'description: Writes the release notes'], ['+', 'allowed-tools: Bash(git log:*)'], ['', '---'], ['−', 'List the merged changes.'], ['+', 'Group the merged changes by what they mean for users.']]) + caution('Its header also sets allowed-tools, which can let it use tools or run commands without asking.'), approve())}
  ${card('plus', 'Add an MCP server', `${thing('calendar', 'Calendar', 'calendar-mcp --read-only')}<div class="icon-pick"><span class="label">Icon</span>${picks.map((n, i) => `<button class="pick ${i === 0 ? 'on' : ''}" title="Use this icon">${ic(n)}</button>`).join('')}</div>`, approve(), { sub: 'For all projects' })}
  ${card('plus', 'Add an MCP server', `${thing('globe', 'Issue tracker', 'mcp.example.com')}<label class="ask-option own">${ic('lock', 16)}<input type="password" placeholder="Key (only you see it)" aria-label="Key"></label>`, approve(), { sub: 'For Website' })}
  ${card('globe', 'Connect to registry.example.com', '', allow(), { sub: 'New to this project' })}
  ${card('sparkle', 'Auto wasn’t sure', command('rm -rf ~/Documents/old-site'), allow(false), { tone: 'risk', sub: 'Deletes a folder the task doesn’t mention' })}
  ${card('arrowUp', 'Push wait-for-merge', sent([['2 new commits', '5f2c Wait for the merged event<br>81ab Add a test']]), allow(false), { sub: 'https://github.com/alex/site, in your name. On Website' })}
  ${card('chat', 'Review pull request 12', sent([['', 'Two things.'], ['src/sync.rs, line 40', 'Is 5 seconds enough?']]), allow(false), { sub: 'github.com/alex/site, in your name. On Website' })}
  ${card('chat', 'Comment on issue 3', sent([['', 'Same here.']], ['Not this project’s repository']), allow(false), { tone: 'risk', sub: 'github.com/other/lib, in your name. On Website' })}
  ${mailCard()}${mailCard(true)}${mailFreeCard()}${mailAllCard()}${mailFreeCard(true)}${mailReceiverCard()}
  ${card('server', 'Work on your server “home”?', sent([['Only look', 'Runs a short list of commands that only read, also with admin rights. It can see almost everything there, private files included.'], ['Look and change', 'Can change everything there, also with admin rights. Deleting data, restarting the machine, passwords and a few other things still ask.'], ['', 'Nothing on this computer can be changed from there. It ends with this chat, or when you end it.'], ['Why, in the agent’s words, not checked', 'To find out why the backup stopped.'], ['The server’s key', 'ssh-ed25519 SHA256:47DEQpj8HBSa+/TImW+5JCeuQeRkm5NMpJWZG3hSuFU']]) + always, btn('Don’t allow') + btn('Only look') + btn('Look and change', 'primary'), { sub: 'alex@home.example.net. On Website' })}
  ${card('server', 'Work on these servers?', sent([['Only look', 'Runs a short list of commands that only read, also with admin rights. It can see almost everything there, private files included.'], ['Look and change', 'Can change everything there, also with admin rights. Deleting data, restarting the machine, passwords and a few other things still ask.'], ['', 'Nothing on this computer can be changed from there. It ends with this chat, or when you end it.'], ['Why, in the agent’s words, not checked', 'To move the backup.'], ['The servers’ keys', 'home: ssh-ed25519 SHA256:47DEQpj8HBSa+/TImW+5JCeuQeRkm5NMpJWZG3hSuFU<br>backup: ssh-ed25519 SHA256:47DEQpj8HBSa+/TImW+5JCeuQeRkm5NMpJWZG3hSuFU']]) + serverRow('home', 'Look and change') + serverRow('backup', 'Only look') + always, btn('Don’t allow') + btn('Allow', 'primary'), { sub: 'On Website' })}
  ${card('server', 'Is “home” your server?', sent([['', 'The device this chat runs on has never connected to it. Is this really your server?'], ['To check it', 'On the server itself, or in your provider’s console, run ssh-keygen -lf /etc/ssh/ssh_host_ed25519_key.pub and compare it with the key below.'], ['The server’s key', 'ssh-ed25519 SHA256:47DEQpj8HBSa+/TImW+5JCeuQeRkm5NMpJWZG3hSuFU']]), btn('Don’t connect') + btn('Yes, it’s mine', 'primary'), { sub: 'alex@home.example.net. On Website' })}
  ${card('shieldAlert', 'The identity of “home” has changed', sent([['', 'It shows another key than when you last connected. That’s normal after a reinstall, but it can also mean that someone is in between. If you don’t know why it changed, don’t connect.'], ['', 'Everything you allowed for this server has ended, in every chat and project.'], ['The key before', 'ssh-ed25519 SHA256:47DEQpj8HBSa+/TImW+5JCeuQeRkm5NMpJWZG3hSuFU'], ['The key now', 'ssh-ed25519 SHA256:n4bQgYhMfWWaL+qgxVrQFaO/TxsrC4Is0V1sFbDwCgg']]), btn('Connect anyway') + btn('Don’t connect', 'primary'), { tone: 'risk', sub: 'alex@home.example.net. On Website' })}
  ${card('server', 'Run this on “home”?', command('sudo reboot', ['Restarts or shuts down']), allow(false), { tone: 'risk', sub: 'alex@home.example.net. On Website' })}
  ${card('pullRequest', 'Open a pull request', `<b class="ask-lead">Wait for the merged event in the sync test</b>${route('aitvaras/chat-7f3a', 'main')}`, allow(false), { sub: 'As a draft' })}
  ${card('compose', 'Start a subchat?', `<label class="ask-option own"><input value="Check that the new migration keeps every row, and list what it changes." aria-label="Brief"></label><div class="row" style="gap:6px"><span class="chip">${ic('server', 13, 'dim')}Home server</span><span class="chip">Claude Opus, Medium</span><span class="chip">${ic('sparkle', 13, 'dim')}Auto</span><span class="chip">${ic('branch', 13, 'dim')}Own worktree</span></div>`, btn('Don’t start') + btn('Start', 'primary'), { sub: 'The migration can be checked while the test runs' })}
  ${card('terminal', 'Run a command', command('npm run migrate -- --dry-run'), allow(), { sub: '<a>Check the migration</a>, subchat. See what the migration would do' })}
  ${card('bulb', 'Save to memory', '<p class="ask-lead">The tomatoes are sown in the first week of April.</p>', allow(), { sub: 'For Garden planner' })}
  ${lbl('Nothing to decide')}
  ${card('bulb', 'Prefers short answers with the result first', '', btn('Forget', 'plain') + btn('Edit'), { tone: 'quiet', sub: 'Remembered in “Plan the week”, only local models' })}
  ${card('check', 'The sync test waits for the merged event', '<p>All 20 CI runs passed.</p><div class="row" style="gap:6px"><span class="chip">sync_test.rs</span><span class="chip">ci.yml</span></div>', '', { tone: 'done', sub: '2 files changed' })}
  ${card('download', 'Home server needs a Claude Code update for Opus 6', '', btn('Not now') + btn('Open Settings', 'primary'), { tone: 'quiet', sub: 'It is version 2.1.0. Chats there go on working with it.' })}
  ${card('download', 'Claude Code on Home server is too old', '', btn('Open Settings', 'primary'), { tone: 'quiet', sub: 'It is version 2.0.0, and Aitvaras needs at least 2.1.0. Chats there may not work until it is updated.' })}
  ${lbl('One quiet line each')}${memoryLines}
  ${lbl('Once decided')}<div class="ask-after">${resolved('Allowed: npm run build &amp;&amp; npm test')}${resolved('Denied: git push --force', 'x')}${resolved('Allowed on Phone: npm test')}${resolved('No longer waiting', 'clock')}</div>`;
};
