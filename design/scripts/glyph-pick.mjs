// How a chat's glyph is set (design/components/shell-and-sidebar.md, "Chat
// glyph"). Pure, so it is tested here. The core does it for every app
// (core/crates/aitvaras-tools/src/glyphs.rs), with one step more: for a name
// outside the set, the words of the chat's title decide before the fallback.
//
// - Before anything is picked, the chat shows the fallback.
// - After the first exchange the agent proposes one name from the set; it is
//   kept if it is in the set (any spelling of case and spaces), otherwise the
//   fallback is used.
// - Once set, the glyph never changes on its own, even when the chat's topic
//   drifts. It changes only when the user picks one or explicitly asks the
//   agent for a new one.

const normalize = (s) => String(s ?? '').trim().replace(/[\s_-]+(.)/g, (_, c) => c.toUpperCase()).replace(/^./, (c) => c.toLowerCase());

// No agent picks the plain bubble, which says nothing, or the folder, which
// is a project's.
const forChats = (set) => set.glyphs.filter((g) => g.name !== set.fallback && g.name !== 'folder');

// Returns the name in the set for a proposal, or null.
export function resolveGlyph(proposal, set) {
  const want = normalize(proposal).toLowerCase();
  const hit = forChats(set).find((g) => g.name.toLowerCase() === want);
  return hit ? hit.name : null;
}

// current: the chat's glyph or null; proposal: the agent's name;
// reason: 'firstExchange' (automatic) or 'requested' (the user asked the
// agent, or picked it themselves).
export function nextGlyph({ current = null, proposal, reason }, set) {
  if (reason === 'firstExchange') {
    if (current) return current; // already set: never changes on its own
    return resolveGlyph(proposal, set) ?? set.fallback;
  }
  if (reason === 'requested') return resolveGlyph(proposal, set) ?? current ?? set.fallback;
  return current ?? set.fallback;
}

// The instruction the agent gets for picking: every name with its use.
export function pickInstruction(set) {
  const lines = forChats(set).map((g) => `${g.name}: ${g.use}`);
  return `Pick the one glyph that best fits this chat's topic. Answer with the name only.\n${lines.join('\n')}`;
}
