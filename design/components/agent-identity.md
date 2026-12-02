# Agent, service and MCP marks

How the app shows which agent, service or MCP server something belongs to: the
agent chip in the composer, tool bubbles in the activity panel, rows in
Settings. Behavior: `docs/features/agents.md`, "Icons for agents, services and
MCP servers".

## The mark

A 16 pt tile (`radius.sm / 2`) with a 11 pt glyph, followed by the name in
text. The name is always there; the mark never stands alone.

| Kind | Default glyph | Example |
|---|---|---|
| Cloud agent | cloud | Claude · Opus · Medium |
| Local model on this device | chip | Local · Qwen 3 · 8B |
| Model on the user's server peer | server | Server · Llama |
| Service, MCP server | from the shared glyph set (`../glyphs.json`), proposed when added | Calendar |

- **Default color: neutral** (`fill.pressed` tile, primary-text glyph). Dusk is
  never used: it is the accent for primary actions, focus and selection.
- **The user can change the color** (a tile color from a picker; the glyph
  switches to white or ink, whichever has more contrast) and **the icon** (a
  symbol from the set, or an image of their own, shown in the tile with the
  tile's corner radius).
- Aitvaras never ships or suggests third-party logos. A user's own image stays
  on their devices.

## Why the glyph says where it runs

Whether text leaves the user's devices is the distinction that matters (D4, D20,
the local-only switch), so it is the one thing the default mark encodes. Which
company it is, the name says.
