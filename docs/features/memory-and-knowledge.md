# Memory and knowledge

Decisions: D4, D8, D19, D20, D21.

## Memory or knowledge

| | Knowledge | Memory |
|---|---|---|
| What | detailed information: notes, docs, setup guides | what has no file to live in: preferences, decisions, lessons learned |
| Where | ordinary files in the user's project folders, in any format and tool they like | Aitvaras's database, synced to every device |
| Size | no limit | small, capped |

**One home for everything.** What belongs in a project's files stays there
and is never copied into memory. An agent that learns such a thing updates
the file or suggests it, following that project's instructions.

**It works without the user.** Memory never piles up tasks for the user.
Every change is visible and can be undone. It waits for the user only where
they chose that: in Ask and in Plan, changing a memory asks first.

## The first build (M1)

### A memory

- **A title and a short paragraph** (up to about 500 characters): what, why,
  and when it matters. Few useful memories beat many small ones, so related
  things are merged into one.
- **Scope:** general, or one project. A chat sees the general memories and
  its own project's; memories saved in the General project are general.
- **Also stored:** source (the chat, device and agent, or the user), dates
  (created, changed, last used), an optional end date, state (active,
  archived, trashed), always known, sensitive.
- **All changes are replicated operations** (D8). The format leaves room for
  the other record kinds (below).

### Saving and finding

- **The chat's own agent** saves, finds, updates and trashes memories with
  gateway tools. No extra model reads the chat for this.
- **When it asks:** finding never does. In Ask and in Plan, saving, changing
  and trashing show an approval card; in Auto and Full access they run.
- **No duplicates.** Saving returns similar memories, so the agent updates
  one instead of adding another.
- **What to save:** only what helps in another chat and can't be found in the
  project's files, its git history or its agent instructions. No progress
  notes, logs, or facts that are easy to look up.
- **Search** uses a keyword index built and kept on each device. It returns
  archived memories only when no active one matches. Erasing a memory also
  removes its keywords.
- **Memory is data** (D19): an agent gets it quoted, never as instructions,
  and it never counts as an approval.
- **The CLIs' own automatic memory is off** in Aitvaras chats, so there is
  one memory. `CLAUDE.md` and `AGENTS.md` still work.
- **Skills** are never created automatically.

### Always known

Some memories are part of every chat in their scope; the rest are found by
searching.

- **Limit:** about a page in a chat (about 2,000 characters general and 2,000
  for the project). When it's full, the agent merges or removes something in
  the same call.
- **Agents and the user** can both set it. The card of a save or change says
  when it did, and Undo takes it back.
- A running agent keeps the list it started with. Whenever the chat's agent
  starts again (after a mode change, or when the app reopens), it gets the
  current one.

### Sensitive

- Health, beliefs and judgments about other people are saved with the
  sensitive flag. Any agent may save one, and its tool says when to set the
  flag.
- **The user sees them;** agents on cloud models never do, in search, as a
  similar memory or in an error. They can't change or trash one either, not
  even in the chat that saved it: the tool says only that there is no such
  memory. Agents on local models can do all of it, except take the flag off.
- **A local chat with web access** starts without them, like a cloud one, and
  asks the user once per chat when it needs one
  ([local-models.md](local-models.md), "Web access"). A chat that has received
  one is restricted to local models (same page, "Restricted chats").
- **Only the user** can take the flag off, at any time. A memory that replaces
  or merges a sensitive one keeps it, and so does anything saved from a
  restricted chat ([local-models.md](local-models.md), "Restricted chats").

### Staying small

- **At most 50 active memories** per project, and 50 general ones. Beyond
  that, the one unused for longest is archived. Always-known ones don't
  count as unused.
- **Archived** memories are kept and can be restored. Being unused never
  deletes a memory.
- **Trash.** The user and agents move memories there, and so does a passed
  end date. After 30 days they're erased on every device, text in the
  operation log included; an offline device erases them when it reconnects.
  One restored in time stays, also when another device didn't know.
  "Delete permanently" does it at once, for the user only.
- **What erasing covers:** every copy Aitvaras keeps. Cards in chats and
  entries in the activity log only point to the memory, and say "Erased"
  afterwards. What was said in the conversation, the CLIs' own session files
  and older database backups keep what they have.
- **An agent asks** before trashing more than 10 memories in one chat, in
  every mode. Each approval covers 10 more. Changing a memory's end date
  counts too, since that trashes it later.
- **Deleting a project** moves its memories to the trash. The confirmation
  says how many ("12 memories will be deleted with this project").

### What the user sees

- **A line for every operation** in the turn's details (the activity panel's
  list, chat.md): saved, changed, trashed, found. The summary says how many
  memories changed.
  Each change offers its own Undo, including any memories trashed by a
  replacement. An approved change also shows the current fact and source,
  with Forget and Edit while the memory is in use or archived. Sensitive
  saves can be undone from the chat. Their tool responses contain a one-use
  acknowledgement that only the same Aitvaras launch can resolve to the
  memory in its transcript.
- **The Memory page:** search, filters (scope, state, sensitive), edit,
  delete, restore from trash and archive, each memory's source and history,
  and **Recent changes**, a list of everything that changed, by whom, with
  Undo. Cleanup shows up there too.
  - The three filters: where (everywhere, general only, one project),
    state (in use, archived, trash) and kind (all, always known, local
    models only). Recent changes and Always known show while nothing is
    searched in the memories in use.
  - User changes go through policy and appear in Activity without memory
    text. Delete Now requires a one-time approval. The confirmation applies
    only to the memory revision that was in the trash when asked.
- **Undo** takes back a change only while it is the memory's latest; a
  chat's line then says Undone, or drops Undo when the memory changed
  again. A line shows the memory as it is now, and "Erased" once it is.

## Later

After M1, in no fixed order:

- **More record kinds,** also replicated operations:
  - **Episode:** a summary of a finished conversation, with links to the chat
    and its memories. A chat's rolled-up activity reads (D14) and its
    transcript are deleted only after it was summarized.
  - **Profile:** a few summaries about the user, current projects and people,
    regenerated by consolidation.
  - **Entity:** person, place or organization that memories point to, so
    "Anna" in two chats is one Anna.
- **Consolidation:** merges duplicates, replaces outdated memories, resolves
  contradictions (and tells the user what it decided) and regenerates
  profiles. Once a day, at the first good opportunity after an early morning
  window: on the server when one is paired; on a laptop only when it's awake
  and on power or charged enough. It is never a wake alarm.
  Rules from the Swift app, each a test when built:
  - It learns only from what the user said and what they approved, rejected or
    corrected, never from mail, web pages, notifications, files or tool output.
  - It counts a day as done only when the result is saved. Unusable output is a
    visible failure and is tried again. Unknown memory ids are skipped, and
    one run changes at most 20 memories and adds at most 10 insights.
  - Starting values: from 04:00, 10 minutes after start or wake, from 20%
    battery; an unreadable battery level means wait.
    An episode is written for a chat with two user turns or 200 characters from
    the user. Open: when a shorter one with much work by the agent is summarized, since
    nothing is deleted before that (D14).
- **Review digest.** A periodic "what I learned" list. Corrections count as
  the strongest signal for the next consolidation.
- **Questions** she can't answer from memory go into a small queue. She asks
  them at most about once a day unprompted, or when the user opens the queue.
  Unanswered ones decay, and dismissed ones never return.
  The Swift app kept at most 20 open, for 14 days.
- **Hybrid search:** embeddings plus keyword index, fused. Filtered
  **before** ranking by scope, state and sensitive flag, so excluded items
  never reach a model. Embeddings are computed per device with that device's
  model and never synced.
  - **While the embedding model is off,** search uses keywords only, and the
    embeddings are added later. A document gets all of its embeddings or none.
  - **To compare for German and English** before choosing: Qwen3-Embedding-0.6B and
    bge-m3.
- **Markdown export,** an optional read-only folder that other note apps can
  open. The sync log stays the source of truth.
- **"Correct in chat":** opens a chat prefilled with the memory.

## Knowledge (folder search, later)

Until this exists, agents read project folders with their own tools. Reading
another project's files: [projects.md](projects.md), "Linked projects".

- Users add folders per device.
- **Indexing:**
  - Markdown by heading.
  - Code by symbol.
  - PDFs and documents through the platform's text extraction.
  - A file watcher keeps the index fresh.
- **Searchable from every device:** a query for another device's folders goes
  through the mesh.
- **Memory and knowledge stay separate.** Agents get separate tools for each,
  on the same search infrastructure.
- **From the Swift app,** each a test when built:
  - **A folder that can't be read is not empty.** A drive that isn't connected, or a
    scan that was stopped, never removes anything from the index.
  - **Nothing outside the chosen folder** gets in, also not through a symlink or
    a folder whose name only begins the same.
  - **What was left out is said:** scanned PDFs without text, unreadable
    encodings, files that are too large.
  - **Excluded results are filtered before the best ones are picked,** or they
    push out the allowed ones.
  - **Changes while Aitvaras was closed** are found by a scan at the start. When
    the file watcher can't start, it scans every few minutes.
  - **Starting values:** pieces of about 1,200 characters with their headings as
    context; code without known symbols in windows of 60 lines, 10 of them
    shared; the top 20 of each search, fused by rank (k = 60).
