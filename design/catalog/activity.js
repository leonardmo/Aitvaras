// The activity panel demo: a scripted run played with the choreography from
// design/motion/choreography.json. Sample content is fictional.
//
// The panel is docked above the composer and keeps one size for the whole
// run, so nothing in the transcript moves. Everything that moves inside it is
// a transform or an opacity change, which the compositor runs at the display's
// full frame rate even while text streams in.
import { icon } from './icons.js';
import { animate, sleep, motionOff, timing } from './motion.js';

const tools = {
  read: { icon: 'doc', name: 'Read' },
  search: { icon: 'search', name: 'Search' },
  edit: { icon: 'pencil', name: 'Edit' },
  terminal: { icon: 'terminal', name: 'Terminal' },
};

export const steps = ['Read the failing test', 'Replace the fixed wait', 'Run the test 20 times', 'Summarize'];

// Narration: one sentence per entry, always the same shape (see
// design/components/activity-panel.md): what it does now, then why or what
// it found.
const script = [
  { step: 0, say: 'Reading the failing sync test to see what it waits for.', think: ['The test fails on CI only, so timing is the likely difference.', 'Start with what the test waits for before it checks the log.'] },
  { tool: 'read', label: 'sync_test.rs', live: 'file', ms: 2200 },
  { say: 'Checking how the merge reports completion, since the test sleeps a fixed 200 ms.', think: ['A fixed sleep is fragile on slower runners.', 'If the merge emits an event, the test can wait for that instead.'] },
  // Faster than the animation: five reads arrive within a few hundred ms and
  // land as one batched view and one bubble with a count.
  { batch: 'read', items: ['sync.rs', 'merge.rs', 'log.rs', 'events.rs', 'clock.rs'] },
  // Too quick to be worth a view: only the icon lands.
  { tool: 'search', label: '"merged" in src/', quick: true },
  { step: 1, say: 'Replacing the fixed wait with the merged event, which sync emits after the log write.', think: ['Keep a timeout so a missing event still fails with a clear message.'] },
  { tool: 'edit', label: '2 files, +14 −6', live: 'edit', ms: 2400 },
  { step: 2, say: 'Running the sync test 20 times to check the fix holds on slow runners.', think: ['Twenty runs in a row should surface the old flake if it is still there.'] },
  { tool: 'terminal', label: 'cargo test sync', live: 'terminal' },
  { step: 3, say: 'Writing the summary: the test now waits for the merged event and all 20 runs passed.', think: ['All runs passed; the change is small and contained to the test.'] },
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
  ['', 'test result: <span class="ok">ok</span>. 20 passed; 0 failed; 3.8 s'],
];

// Edits: a per-file summary with a change bar; the changed lines themselves
// only for a small edit (6 lines or fewer in all).
const edits = [
  { file: 'sync_test.rs', add: 9, del: 4 },
  { file: 'sync.rs', add: 5, del: 2 },
];
const statBar = (add, del) => {
  const boxes = 5;
  const a = Math.round((add / (add + del)) * boxes);
  return `<span class="statbar">${Array.from({ length: boxes }, (_, i) => `<i class="${i < a ? 'a' : 'd'}"></i>`).join('')}</span>`;
};

function liveHtml(kind, beat) {
  const title = (ic, text, meta) => `<div class="live-title">${icon(ic, { size: 13 })}<span>${text}</span><span class="grow"></span><span class="dim">${meta}</span></div>`;
  switch (kind) {
    case 'terminal': return `<div class="live terminal-live"><div class="live-content">${title('terminal', 'Terminal', 'running')}<div class="term-window"><div class="term-lines"></div></div></div></div>`;
    case 'file': return `<div class="live file-live"><div class="live-content">${title('doc', 'sync_test.rs', 'lines 38–40')}
      <pre><span class="ln">38</span>sync.start()
<span class="ln">39</span>try await Task.sleep(for: .milliseconds(200))
<span class="ln">40</span>#expect(log.entries.count == 3)</pre></div></div>`;
    case 'edit': {
      const add = edits.reduce((n, e) => n + e.add, 0);
      const del = edits.reduce((n, e) => n + e.del, 0);
      return `<div class="live file-live"><div class="live-content">${title('pencil', `Edited ${edits.length} files`, `<span class="add">+${add}</span> <span class="del">−${del}</span>`)}
        <ul class="file-stats">${edits.map((e) => `<li><span class="fname">${e.file}</span><span class="add">+${e.add}</span><span class="del">−${e.del}</span>${statBar(e.add, e.del)}</li>`).join('')}</ul></div></div>`;
    }
    case 'batch': return `<div class="live file-live"><div class="live-content">${title(tools[beat.batch].icon, `Reading ${beat.items.length} files`, '')}
      <ul class="batch-list">${beat.items.map((f) => `<li>${icon('doc', { size: 12 })}${f}</li>`).join('')}</ul></div></div>`;
    default: return '';
  }
}

// The panel and its compact form, the working pill, share one slot in the
// chat. The panel is open by default; the collapse button turns it into the
// pill, and clicking the pill opens it again.
export const panelHtml = () => `
  <div class="activity-slot" data-state="open"><div class="act-shape">
  <button class="working compact-pill" hidden aria-expanded="false" title="Show the activity"><span class="spin-dot"></span><span class="w-label">Working</span><span class="w-doing"></span><span class="w-timer">0:00</span><span class="w-expand">${icon('expand', { size: 12, stroke: 2 })}</span></button>
  <div class="live-panel glass">
    <div class="head" role="button" tabindex="0" aria-expanded="true" title="Show less"><span class="tile">${icon('activity', { size: 13, stroke: 2.25 })}</span><span class="head-title">Working</span><span class="meta"><span class="step-count">0 of ${steps.length}</span> · <span class="elapsed">0:00</span></span><button class="btn plain sm replay" title="Play the run again">${icon('undo', { size: 13 })}Replay</button><span class="collapse" aria-hidden="true">${icon('collapse', { size: 13 })}</span></div>
    <div class="progress"><span class="bar"><i class="fill"></i><i class="done"></i></span></div>
    <ul class="steps">${steps.map((s) => `<li class="pending"><span class="mark"></span>${s}</li>`).join('')}</ul>
    <div class="toolbar"><div class="slots"></div><span class="toolbar-empty">Tool calls land here</span></div>
    <div class="stage">
      <div class="stage-idle"><div class="idle-head"><span class="spin-dot"></span><span>Thinking</span><span class="idle-time">0:00</span></div><div class="idle-text"></div></div>
      <div class="stage-live"></div>
      <ol class="stage-history" hidden></ol>
    </div>
    <div class="narration"><div class="lines"></div><button class="btn plain sm history-toggle" aria-pressed="false">History</button></div>
  </div>
  </div></div>`;

const fmt = (s) => `${Math.floor(s / 60)}:${String(Math.floor(s % 60)).padStart(2, '0')}`;
const runs = new WeakMap();
const ms = (name) => timing({ duration: name }).duration;

export async function play(panel) {
  const token = {};
  runs.set(panel, token);
  const alive = () => runs.get(panel) === token && panel.isConnected;
  panel.classList.remove('finished');
  const pill = panel.closest('.activity-slot')?.querySelector('.compact-pill');
  pill?.classList.remove('finished');
  if (pill) { pill.querySelector('.w-label').textContent = 'Working'; pill.querySelector('.w-doing').textContent = ''; }
  panel.querySelector('.head-title').textContent = 'Working';
  panel.querySelector('.slots').innerHTML = '';
  panel.querySelector('.stage-live').innerHTML = '';
  panel.querySelector('.stage-history').innerHTML = '';
  panel.querySelector('.narration .lines').innerHTML = '';
  panel.querySelector('.stage-history').hidden = true;
  panel.querySelector('.idle-text').innerHTML = '';
  panel.querySelector('.stage-idle').hidden = false;
  const after = panel.closest('.column')?.querySelector('.after-panel');
  if (after) after.innerHTML = '';
  let idleSince = performance.now();
  panel._idleReset = () => { idleSince = performance.now(); };
  panel.querySelector('.stage-live').hidden = false;
  panel.querySelector('.stage-live').style.opacity = '';
  panel.querySelector('.history-toggle').setAttribute('aria-pressed', 'false');
  panel.querySelectorAll(':scope > .ghost').forEach((g) => g.remove());
  panel.querySelectorAll('.steps li').forEach((li) => { li.className = 'pending'; li.querySelector('.mark').className = 'mark'; li.querySelector('.mark').innerHTML = ''; });
  panel.querySelector('.bar .fill').style.transform = 'scaleX(0)';
  panel.querySelector('.bar .done').style.opacity = '0';
  const started = performance.now();
  const elapsed = () => (performance.now() - started) / 1000;
  const clock = setInterval(() => {
    if (!alive()) { clearInterval(clock); return; }
    panel.querySelector('.elapsed').textContent = fmt(elapsed());
    if (pill) pill.querySelector('.w-timer').textContent = fmt(elapsed());
    panel.querySelector('.idle-time').textContent = fmt((performance.now() - idleSince) / 1000);
  }, 250);
  const log = (html) => {
    const li = document.createElement('li');
    li.innerHTML = `<span class="h-time">${fmt(elapsed())}</span>${html}`;
    panel.querySelector('.stage-history').append(li);
  };
  const logTool = (ic, text) => log(`<span class="h-icon">${icon(ic, { size: 11 })}</span><span class="h-tool">${text}</span>`);

  for (const beat of script) {
    if (!alive()) return;
    if (beat.step !== undefined) advance(panel, beat.step);
    if (beat.say) {
      say(panel, beat.say);
      log(`<span class="h-mark"></span><span class="h-say">${beat.say}</span>`);
      if (beat.think) await think(panel, beat.think);
      else await sleep(1400);
    }
    if (beat.quick) {
      land(panel, tools[beat.tool].icon, `${tools[beat.tool].name}: ${beat.label}`);
      logTool(tools[beat.tool].icon, `${tools[beat.tool].name} ${beat.label}`);
      await sleep(700);
    } else if (beat.batch) {
      await showLive(panel, liveHtml('batch', beat));
      for (const li of panel.querySelectorAll('.stage-live .batch-list li')) {
        animate(li, [{ opacity: 0, transform: 'translateX(-6px)' }, { opacity: 1, transform: 'none' }], { spring: 'quick' });
        await sleep(120);
      }
      await sleep(ms('liveMinDwell'));
      if (!alive()) return;
      await toToolbar(panel, tools[beat.batch].icon, `${tools[beat.batch].name}: ${beat.items.length} files`, beat.items.length);
      logTool(tools[beat.batch].icon, `Read ${beat.items.join(', ')}`);
    } else if (beat.tool) {
      await showLive(panel, liveHtml(beat.live, beat));
      if (beat.live === 'terminal') await runTerminal(panel, alive);
      else await sleep(beat.ms);
      if (!alive()) return;
      await toToolbar(panel, tools[beat.tool].icon, `${tools[beat.tool].name}: ${beat.label}`);
      logTool(tools[beat.tool].icon, `${tools[beat.tool].name} ${beat.label}`);
    }
    if (beat.done) {
      advance(panel, steps.length);
      clearInterval(clock);
      panel.querySelector('.head-title').textContent = 'Finished';
      panel.classList.add('finished');
      if (pill) { pill.classList.add('finished'); pill.querySelector('.w-label').textContent = 'Finished'; }
      say(panel, 'Finished: the test now waits for the merged event, and all 20 runs passed.');
      panel.querySelector('.stage-idle').hidden = true;
      const below = panel.closest('.column')?.querySelector('.after-panel');
      if (below) {
        below.innerHTML = '<p>The test waited a fixed 200 ms before checking the merged log, which was too short on slower CI runners. It now waits for the <code>merged</code> event, with a 5 s timeout that fails with a clear message.</p><p>All 20 CI runs passed. Nothing is committed yet.</p>';
        animate(below, [{ opacity: 0, transform: 'translateY(6px)' }, { opacity: 1, transform: 'none' }], { spring: 'smooth' });
      }
      const calls = panel.querySelectorAll('.slot').length;
      const stage = panel.querySelector('.stage-live');
      stage.innerHTML = `<div class="live summary-live"><div class="live-content">
        <div class="sum-row"><span class="sum-k">Time</span><span>${fmt(elapsed())}</span></div>
        <div class="sum-row"><span class="sum-k">Tools</span><span>${calls} bubbles, ${calls + 4} calls</span></div>
        <div class="sum-row"><span class="sum-k">Changed</span><span>2 files, <span class="add">+14</span> <span class="del">−6</span></span></div>
        <div class="sum-row"><span class="sum-k">Tests</span><span>20 of 20 passed</span></div></div></div>`;
      animate(stage.firstElementChild, [{ opacity: 0 }, { opacity: 1 }], { duration: 'slow', easing: 'out' });
      animate(panel.querySelector('.bar .done'), [{ opacity: 0 }, { opacity: 1 }], { duration: 'slow', easing: 'standard' });
      setTimeout(() => window.checkCentering?.(), 600);
    }
  }
}

function say(panel, text) {
  const pillText = panel.closest('.activity-slot')?.querySelector('.compact-pill .w-doing');
  if (pillText) pillText.textContent = text.replace(/^Finished:\s*/, ''); // the label already says Finished
  const box = panel.querySelector('.narration .lines');
  // The old sentence leaves quickly before the new one arrives, so the two
  // never overlap as text.
  for (const old of [...box.children]) {
    animate(old, [{ opacity: 1, transform: 'none' }, { opacity: 0, transform: 'translateY(-6px)' }], { duration: 'fast', easing: 'out' }).then(() => old.remove());
  }
  const line = document.createElement('div');
  line.className = 'line';
  line.textContent = text;
  box.append(line);
  animate(line, [{ opacity: 0 }, { opacity: 1 }], { duration: 'narrationFade', easing: 'out', delay: '120ms' });
  animate(line, [{ transform: 'translateY(6px)' }, { transform: 'none' }], { spring: 'smooth', delay: '120ms' });
}

function advance(panel, index) {
  const items = [...panel.querySelectorAll('.steps li')];
  items.forEach((li, i) => {
    const want = i < index ? 'done' : i === index ? 'active' : 'pending';
    if (li.className === want) return;
    li.className = want;
    const mark = li.querySelector('.mark');
    mark.className = `mark ${want === 'active' ? 'spin-dot' : ''}`;
    mark.innerHTML = want === 'done' ? '<svg class="dot-glyph" viewBox="0 0 12 12" aria-hidden="true"><path d="M3.1 6.1 5.2 8.2 8.9 3.8" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"/></svg>' : '';
  });
  const n = Math.min(index, items.length);
  panel.querySelector('.step-count').textContent = `${n} of ${items.length}`;
  const fill = panel.querySelector('.bar .fill');
  const from = fill.style.transform || 'scaleX(0)';
  const to = `scaleX(${n / items.length})`;
  fill.style.transform = to;
  animate(fill, [{ transform: from }, { transform: to }], { spring: 'smooth' });
}

// The live view enters its fixed stage: a fade and a short rise, no resize.
async function showLive(panel, html) {
  const stage = panel.querySelector('.stage-live');
  stage.innerHTML = html;
  const live = stage.querySelector('.live');
  // The thinking layer steps back first, so the two never blend as text.
  const idle = panel.querySelector('.stage-idle');
  idle.getAnimations().forEach((x) => x.cancel());
  animate(idle, [{ opacity: 1 }, { opacity: 0 }], { duration: 'fast', easing: 'out' });
  animate(live, [{ opacity: 0 }, { opacity: 1 }], { duration: 'slow', easing: 'out', delay: '80ms' });
  await animate(live, [{ transform: 'translateY(14px)' }, { transform: 'none' }], { spring: 'calm' });
}

// The command shows at once; its output arrives in one piece when it ends,
// since that is what Claude Code reports. The block slides up, without reflow.
async function runTerminal(panel, alive) {
  const live = panel.querySelector('.stage-live .live');
  const lines = live.querySelector('.term-lines');
  const add = (rows) => {
    const before = lines.offsetHeight;
    lines.insertAdjacentHTML('beforeend', rows.map(([cls, text]) => `<div class="${cls}">${text}</div>`).join(''));
    animate(lines, [{ transform: `translateY(${lines.offsetHeight - before}px)` }, { transform: 'none' }], { spring: 'quick' });
    for (const row of [...lines.children].slice(-rows.length)) animate(row, [{ opacity: 0 }, { opacity: 1 }], { duration: 'standard', easing: 'out' });
  };
  add(termLines.slice(0, 1));
  await sleep(motionOff() ? 800 : 2600);
  if (!alive()) return;
  add(termLines.slice(1));
  live.querySelector('.live-title .dim').textContent = 'finished';
  await sleep(1800);
}

function newSlot(panel, ic, label, count) {
  const slots = panel.querySelector('.slots');
  const slot = document.createElement('span');
  slot.className = 'slot';
  slot.innerHTML = `<span class="bubble" title="${label}">${icon(ic, { size: 14 })}${count ? `<span class="count">${count}</span>` : ''}</span>`;
  slots.append(slot);
  slots.parentElement.scrollLeft = slots.parentElement.scrollWidth; // pinned to the newest
  return slot.querySelector('.bubble');
}

// A quick call lands its icon directly.
function land(panel, ic, label, count) {
  const bubble = newSlot(panel, ic, label, count);
  animate(bubble, [{ opacity: 0, transform: 'scale(.5)' }, { opacity: 1, transform: 'none' }], { spring: 'pop' });
  return bubble;
}

// Between tool calls the stage shows the model's thinking: a soft flowing
// wash, "Thinking" with the time since the last action, and the reasoning
// summary lines as the provider streams them (when it offers them).
async function think(panel, lines) {
  const box = panel.querySelector('.idle-text');
  for (const old of [...box.children]) animate(old, [{ opacity: 1 }, { opacity: 0 }], { duration: 'fast', easing: 'out' }).then(() => old.remove());
  await sleep(150);
  for (const text of lines) {
    const p = document.createElement('p');
    p.textContent = text;
    box.append(p);
    animate(p, [{ opacity: 0, transform: 'translateY(4px)' }, { opacity: 1, transform: 'none' }], { spring: 'smooth' });
    await sleep(1100);
  }
}

// The live view shrinks into its new bubble, in one continuous move. Nothing
// is scaled: a ghost covers the area spanning the live view and the bubble,
// and only its clip animates, from the live view's rounded rectangle to the
// bubble's. All four sides move in evenly and the corner radius grows in real
// points, so the box never turns into an oval; it ends as a 28 pt square with
// 14 pt corners, which is the bubble's circle. Meanwhile the content fades, the
// view's color (dark for a terminal) cross-fades into the bubble's, and the
// thinking layer is already back beneath it, so the stage is never blank.
async function toToolbar(panel, ic, label, count) {
  const stage = panel.querySelector('.stage-live');
  const live = stage.querySelector('.live');
  const bubble = newSlot(panel, ic, label, count);
  bubble.style.opacity = '0';
  const p = panel.getBoundingClientRect();
  const from = live.getBoundingClientRect();
  const to = bubble.getBoundingClientRect();
  const r0 = parseFloat(getComputedStyle(live).borderTopLeftRadius);
  panel._idleReset?.();
  const idle = panel.querySelector('.stage-idle');
  idle.querySelector('.idle-text').innerHTML = '';
  idle.getAnimations().forEach((x) => x.cancel());
  animate(idle, [{ opacity: 0 }, { opacity: 1 }], { duration: 'standard', easing: 'out' });

  const u = { left: Math.min(from.left, to.left), top: Math.min(from.top, to.top), right: Math.max(from.right, to.right), bottom: Math.max(from.bottom, to.bottom) };
  const inset = (r, radius) => `inset(${r.top - u.top}px ${u.right - r.right}px ${u.bottom - r.bottom}px ${r.left - u.left}px round ${radius}px)`;
  const ghost = document.createElement('div');
  ghost.className = `ghost ${live.classList.contains('terminal-live') ? 'terminal-live' : 'file-live'}`;
  Object.assign(ghost.style, { left: `${u.left - p.left}px`, top: `${u.top - p.top}px`, width: `${u.right - u.left}px`, height: `${u.bottom - u.top}px`, clipPath: inset(from, r0) });
  const content = live.querySelector('.live-content');
  Object.assign(content.style, { position: 'absolute', left: `${from.left - u.left}px`, top: `${from.top - u.top}px`, width: `${from.width}px`, height: `${from.height}px` });
  ghost.append(content);
  const tint = document.createElement('div');
  tint.className = 'ghost-tint';
  ghost.append(tint);
  panel.append(ghost);
  live.remove();

  const t = timing({ spring: 'glide' });
  const off = motionOff();
  const move = animate(ghost, [{ clipPath: inset(from, r0) }, { clipPath: inset(to, to.height / 2) }], { spring: 'glide' });
  content.animate([{ opacity: 1 }, { opacity: 0 }], { duration: off ? 1 : t.duration * 0.3, easing: 'ease-out', fill: 'both' });
  tint.animate([{ opacity: 0 }, { opacity: 1 }], { duration: off ? 1 : t.duration * 0.45, delay: off ? 0 : t.duration * 0.1, easing: 'ease-in-out', fill: 'both' });
  // The bubble's icon fades in under the landing ghost; the ghost then
  // dissolves into it.
  setTimeout(() => { bubble.style.opacity = ''; animate(bubble, [{ opacity: 0 }, { opacity: 1 }], { duration: 'fast', easing: 'out' }); }, off ? 0 : t.duration * 0.45);
  await move;
  await animate(ghost, [{ opacity: 1 }, { opacity: 0 }], { duration: 'fast', easing: 'out' });
  ghost.remove();
}

// History replaces the stage (same size, a crossfade): the panel never
// changes size.
export function toggleHistory(button) {
  const panel = button.closest('.live-panel');
  const hist = panel.querySelector('.stage-history');
  const live = panel.querySelector('.stage-live');
  const open = button.getAttribute('aria-pressed') !== 'true';
  button.setAttribute('aria-pressed', String(open));
  const [show, hide] = open ? [hist, live] : [live, hist];
  show.hidden = false;
  animate(show, [{ opacity: 0 }, { opacity: 1 }], { duration: 'standard', easing: 'out' });
  animate(hide, [{ opacity: 1 }, { opacity: 0 }], { duration: 'standard', easing: 'out' }).then(() => { if (button.getAttribute('aria-pressed') === String(open)) hide.hidden = true; });
  if (open) hist.scrollTop = hist.scrollHeight;
}

// Collapse and expand: one shape changes width, height and corner radius
// together, so its corner travels in a single diagonal, and it carries the
// shadow, which shrinks and fades with it. The panel inside keeps its size
// and is clipped by the shape; its content fades out first (or in last) and
// the pill fades in (or out). Everything is one layout animation on one
// thread, so it can't split into two movements, running or finished; the
// chat below follows the shape. Interface motion: spring.snappy.
export async function toggleCompact(el) {
  const slot = el.closest('.activity-slot');
  if (slot.dataset.busy) return;
  const shape = slot.querySelector('.act-shape');
  const panel = slot.querySelector('.live-panel');
  const pill = slot.querySelector('.compact-pill');
  const collapsing = slot.dataset.state === 'open';
  const from = shape.getBoundingClientRect(); // measured at rest, before anything changes
  slot.dataset.busy = '1';
  const fullW = slot.getBoundingClientRect().width;
  pill.hidden = false;
  panel.hidden = false;
  panel.style.width = `${fullW}px`; // the panel never reflows while the shape changes
  const pillR = pill.getBoundingClientRect();
  const to = collapsing ? { width: pillR.width, height: pillR.height } : { width: fullW, height: panel.getBoundingClientRect().height };
  const rPanel = parseFloat(getComputedStyle(panel).borderTopLeftRadius);
  const rPill = pillR.height / 2;
  const shadow = getComputedStyle(document.documentElement).getPropertyValue('--shadow-floating').trim();
  const noShadow = '0px 0px 0px 0px rgba(0, 0, 0, 0)';
  const kids = [...panel.children];
  const off = motionOff();
  const t = timing({ spring: 'snappy' });
  const a = { width: `${from.width}px`, height: `${from.height}px`, borderRadius: `${collapsing ? rPanel : rPill}px`, boxShadow: collapsing ? shadow : noShadow };
  const b = { width: `${to.width}px`, height: `${to.height}px`, borderRadius: `${collapsing ? rPill : rPanel}px`, boxShadow: collapsing ? noShadow : shadow };
  const fade = (node, from0, to1, start, len) => node.animate([{ opacity: from0 }, { opacity: to1 }], { duration: off ? 1 : t.duration * len, delay: off ? 0 : t.duration * start, easing: 'ease-out', fill: 'both' });
  if (collapsing) {
    kids.forEach((k) => fade(k, 1, 0, 0, 0.25));
    fade(panel, 1, 0, 0.3, 0.5); // the panel's own glass fades as the pill arrives
    fade(pill, 0, 1, 0.3, 0.45);
  } else {
    fade(pill, 1, 0, 0, 0.25);
    fade(panel, 0, 1, 0, 0.4);
    kids.forEach((k) => fade(k, 0, 1, 0.35, 0.45));
  }
  await animate(shape, [a, b], { spring: 'snappy' });
  [shape, panel, pill, ...kids].forEach((x) => x.getAnimations().forEach((an) => an.cancel()));
  panel.style.width = '';
  slot.dataset.state = collapsing ? 'closed' : 'open';
  panel.querySelector('.head').setAttribute('aria-expanded', String(!collapsing));
  pill.setAttribute('aria-expanded', String(!collapsing));
  if (collapsing) panel.hidden = true; else pill.hidden = true;
  delete slot.dataset.busy;
  window.checkCentering?.();
}
