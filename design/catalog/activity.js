// The activity panel demo: a scripted run played with the choreography from
// design/motion/choreography.json. Sample content is fictional.
import { icon } from './icons.js';
import { animate, animateHeight, sleep, motionOff } from './motion.js';

const tools = {
  read: { icon: 'doc', name: 'Read' },
  search: { icon: 'search', name: 'Search' },
  edit: { icon: 'pencil', name: 'Edit' },
  terminal: { icon: 'terminal', name: 'Terminal' },
  web: { icon: 'globe', name: 'Web' },
};

export const steps = ['Read the failing test', 'Replace the fixed wait', 'Run the test 20 times', 'Summarize'];

// Narration follows the scheme in design/components/activity-panel.md:
// Doing (always), Found (when something was learned), Next (always).
const script = [
  { step: 0, say: { doing: 'Reading the failing sync test', next: 'Find what the test waits for' } },
  { tool: 'read', label: 'sync_test.rs', live: 'file', ms: 2600 },
  { say: { doing: 'Checking how the merge reports completion', found: 'The test sleeps a fixed 200 ms before it checks', next: 'Wait for the merged event instead' } },
  { tool: 'search', label: '"merged" in src/', live: 'search', ms: 2200 },
  { step: 1, say: { doing: 'Replacing the fixed wait with the merged event', found: 'sync emits .merged after the log write', next: 'Run the test 20 times' } },
  { tool: 'edit', label: 'sync_test.rs +3 −1', live: 'diff', ms: 2600 },
  { step: 2, say: { doing: 'Running the sync test 20 times', next: 'Summarize the result' } },
  { tool: 'terminal', label: 'cargo test sync', live: 'terminal', ms: 0 },
  { step: 3, say: { doing: 'Writing the summary', found: 'All 20 runs passed', next: 'Done' } },
  { done: true },
];

const termLines = [
  ['cmd', '$ cargo test sync -- --test-threads 1'],
  ['dim', '   Compiling aitvaras-sync v0.1.0'],
  ['', 'running 20 tests'],
  ['', 'test merge_waits_for_event ... <span class="ok">ok</span>'],
  ['', 'test merge_times_out_cleanly ... <span class="ok">ok</span>'],
  ['', 'test merge_keeps_order ... <span class="ok">ok</span>'],
  ['dim', '…'],
  ['', 'test result: <span class="ok">ok</span>. 20 passed; 0 failed; finished in 3.8 s'],
];

function liveHtml(kind) {
  switch (kind) {
    case 'terminal': return `<div class="live terminal-live"><div class="live-content"><div class="live-title">${icon('terminal', { size: 13 })}Terminal<span class="grow"></span><span class="dim">running</span></div><div class="term-lines"></div></div></div>`;
    case 'file': return `<div class="live file-live"><div class="live-content"><div class="live-title">${icon('doc', { size: 13 })}sync_test.rs<span class="grow"></span><span class="dim">lines 38–44</span></div>
      <pre><span class="ln">38</span>  sync.start()
<span class="ln">39</span>  <span class="hl">try await Task.sleep(for: .milliseconds(200))</span>
<span class="ln">40</span>  #expect(log.entries.count == 3)</pre></div></div>`;
    case 'search': return `<div class="live file-live"><div class="live-content"><div class="live-title">${icon('search', { size: 13 })}Search “merged”<span class="grow"></span><span class="dim">3 matches</span></div>
      <pre><span class="ln">sync.rs:112</span>  emit(.merged)
<span class="ln">sync.rs:140</span>  case merged
<span class="ln">log.rs:58</span>   // after merged, the log is final</pre></div></div>`;
    case 'diff': return `<div class="live file-live"><div class="live-content"><div class="live-title">${icon('pencil', { size: 13 })}sync_test.rs<span class="grow"></span><span class="dim">+3 −1</span></div>
      <pre><span class="del">−  try await Task.sleep(for: .milliseconds(200))</span>
<span class="add">+  try await sync.until(.merged, timeout: .seconds(5))</span></pre></div></div>`;
    default: return '';
  }
}

export const panelHtml = () => `
  <div class="activity live-panel">
    <div class="head"><span class="tile">${icon('activity', { size: 13, stroke: 2.25 })}</span>Activity<span class="meta"><span class="step-count">0 of ${steps.length}</span> · <span class="elapsed">0:00</span></span><button class="btn plain sm replay" title="Play the run again">${icon('undo', { size: 13 })}Replay</button></div>
    <div class="progress"><span class="bar"></span></div>
    <ul class="steps">${steps.map((s) => `<li class="pending"><span class="mark"></span>${s}</li>`).join('')}</ul>
    <div class="toolbar"><div class="slots"></div><span class="toolbar-empty">Tool calls land here</span></div>
    <div class="live-space"></div>
    <div class="narration">
      <div class="current"></div>
      <button class="btn plain sm history-toggle" aria-expanded="false">${icon('chevronRight', { size: 12, cls: 'chev' })}History<span class="count"></span></button>
      <div class="history" style="height:0"><ol class="history-list"></ol></div>
    </div>
  </div>`;

const sayHtml = ({ doing, found, next }) => `
  <div class="n-row"><span class="n-k">Doing</span><span class="n-v">${doing}</span></div>
  ${found ? `<div class="n-row"><span class="n-k">Found</span><span class="n-v">${found}</span></div>` : ''}
  <div class="n-row"><span class="n-k">Next</span><span class="n-v">${next}</span></div>`;

const fmt = (s) => `${Math.floor(s / 60)}:${String(Math.floor(s % 60)).padStart(2, '0')}`;

const runs = new WeakMap();

export async function play(panel) {
  const token = {};
  runs.set(panel, token);
  const alive = () => runs.get(panel) === token && panel.isConnected;
  // reset
  panel.querySelector('.slots').innerHTML = '';
  panel.querySelector('.live-space').innerHTML = '';
  panel.querySelector('.current').innerHTML = '';
  panel.querySelector('.history-list').innerHTML = '';
  panel.querySelector('.count').textContent = '';
  panel.querySelectorAll('.steps li').forEach((li) => { li.className = 'pending'; li.querySelector('.mark').innerHTML = ''; });
  panel.querySelector('.bar').style.width = '0%';
  const started = performance.now();
  const clock = setInterval(() => {
    if (!alive()) { clearInterval(clock); return; }
    panel.querySelector('.elapsed').textContent = fmt((performance.now() - started) / 1000);
  }, 250);

  const history = panel.querySelector('.history-list');
  const addHistory = (html) => {
    const li = document.createElement('li');
    li.innerHTML = html;
    history.append(li);
    panel.querySelector('.count').textContent = ` · ${history.children.length}`;
    const box = panel.querySelector('.history');
    if (panel.querySelector('.history-toggle').getAttribute('aria-expanded') === 'true') box.style.height = '';
  };

  for (const beat of script) {
    if (!alive()) return;
    if (beat.step !== undefined) await advance(panel, beat.step);
    if (beat.say) {
      const cur = panel.querySelector('.current');
      cur.innerHTML = sayHtml(beat.say);
      animate(cur, [{ opacity: 0 }, { opacity: 1 }], { duration: 'narrationFade', easing: 'out' });
      animate(cur, [{ transform: 'translateY(6px)' }, { transform: 'none' }], { spring: 'smooth' });
      addHistory(`<span class="h-k">Doing</span>${beat.say.doing}${beat.say.found ? `<span class="h-found">Found: ${beat.say.found}</span>` : ''}`);
      await sleep(1600);
    }
    if (beat.tool) {
      await runTool(panel, beat, alive);
      addHistory(`<span class="h-tool">${icon(tools[beat.tool].icon, { size: 12 })}</span>${tools[beat.tool].name}: ${beat.label}`);
    }
    if (beat.done) {
      await advance(panel, steps.length);
      panel.querySelector('.current').innerHTML = sayHtml({ doing: 'Finished', found: 'The test waits for the merged event; 20 of 20 runs passed', next: 'Your review' });
      clearInterval(clock);
      setTimeout(() => window.checkCentering?.(), 300);
    }
  }
}

async function advance(panel, index) {
  const items = [...panel.querySelectorAll('.steps li')];
  items.forEach((li, i) => {
    const want = i < index ? 'done' : i === index ? 'active' : 'pending';
    if (li.className === want) return;
    li.className = want;
    const mark = li.querySelector('.mark');
    mark.className = `mark ${want === 'active' ? 'spin-dot' : ''}`;
    mark.innerHTML = want === 'done' ? '<svg class="dot-glyph" viewBox="0 0 12 12" aria-hidden="true"><path d="M3.1 6.1 5.2 8.2 8.9 3.8" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"/></svg>' : '';
  });
  panel.querySelector('.step-count').textContent = `${Math.min(index, items.length)} of ${items.length}`;
  const bar = panel.querySelector('.bar');
  const from = bar.style.width || '0%';
  const to = `${(Math.min(index, items.length) / items.length) * 100}%`;
  bar.style.width = to;
  await animate(bar, [{ width: from }, { width: to }], { spring: 'smooth' });
}

async function runTool(panel, beat, alive) {
  const space = panel.querySelector('.live-space');
  // open the live view
  space.innerHTML = liveHtml(beat.live);
  const live = space.querySelector('.live');
  const content = live.querySelector('.live-content');
  space.style.height = '0px';
  animate(content, [{ opacity: 0 }, { opacity: 1 }], { duration: 'slow', easing: 'out', delay: '250ms' });
  await animateHeight(space, 'auto', { spring: 'calm' });
  if (beat.live === 'terminal') {
    const lines = live.querySelector('.term-lines');
    for (const [cls, text] of termLines) {
      if (!alive()) return;
      const div = document.createElement('div');
      div.className = cls;
      div.innerHTML = text;
      lines.append(div);
      space.style.height = '';
      animate(div, [{ opacity: 0 }, { opacity: 1 }], { duration: 'standard', easing: 'out' });
      await sleep(motionOff() ? 300 : 650);
    }
    live.querySelector('.live-title .dim').textContent = 'finished';
    await sleep(900);
  } else {
    await sleep(beat.ms);
  }
  if (!alive()) return;
  await toToolbar(panel, beat);
}

// The live view shrinks into its new bubble in the tool bar.
async function toToolbar(panel, beat) {
  const space = panel.querySelector('.live-space');
  const live = space.querySelector('.live');
  const slots = panel.querySelector('.slots');
  const slot = document.createElement('span');
  slot.className = 'slot';
  slot.innerHTML = `<span class="bubble" title="${tools[beat.tool].name}: ${beat.label}">${icon(tools[beat.tool].icon, { size: 14 })}</span>`;
  slots.append(slot);
  slots.parentElement.scrollLeft = slots.parentElement.scrollWidth; // pinned to the newest
  const bubble = slot.querySelector('.bubble');
  bubble.style.opacity = '0';
  animate(slot, [{ width: '0px' }, { width: `${slot.getBoundingClientRect().width}px` }], { spring: 'smooth' });

  const p = panel.getBoundingClientRect();
  const from = live.getBoundingClientRect();
  const to = bubble.getBoundingClientRect();
  // Lift the live view out of the flow so its space can close under it.
  space.style.height = `${space.getBoundingClientRect().height}px`;
  Object.assign(live.style, { position: 'absolute', left: `${from.left - p.left}px`, top: `${from.top - p.top}px`, width: `${from.width}px`, height: `${from.height}px`, margin: '0', zIndex: '3' });
  panel.append(live);
  const content = live.querySelector('.live-content');
  animate(content, [{ opacity: 1 }, { opacity: 0 }], { duration: 'standard', easing: 'out' });
  animateHeight(space, 0, { spring: 'calm' });
  await animate(live, [
    { left: `${from.left - p.left}px`, top: `${from.top - p.top}px`, width: `${from.width}px`, height: `${from.height}px`, borderRadius: getComputedStyle(live).borderRadius },
    { left: `${to.left - p.left}px`, top: `${to.top - p.top}px`, width: `${to.width}px`, height: `${to.height}px`, borderRadius: `${to.height / 2}px` },
  ], { spring: 'calm' });
  live.remove();
  space.innerHTML = '';
  space.style.height = '';
  bubble.style.opacity = '';
  animate(bubble, [{ opacity: 0, transform: 'scale(.6)' }, { opacity: 1, transform: 'none' }], { spring: 'pop' });
}

export function toggleHistory(button) {
  const panel = button.closest('.live-panel');
  const box = panel.querySelector('.history');
  const open = button.getAttribute('aria-expanded') !== 'true';
  button.setAttribute('aria-expanded', String(open));
  animateHeight(box, open ? 'auto' : 0, { spring: 'smooth' });
}
