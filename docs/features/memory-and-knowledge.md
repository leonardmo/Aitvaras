# Memory and knowledge

Decisions: D4, D8, D19, D20, D21.

## Records

| Kind | What | Notes |
|---|---|---|
| Fact | one typed statement ("prefers 50-minute focus blocks") | entities, source (chat/mail/user), project tag, `created`, `valid_from`, optional `expires`, last confirmed/used, sensitive flag |
| Episode | summary of a finished conversation | links to the chat and the facts it produced |
| Profile | a few always-loaded summaries (about the user, current projects, people) | regenerated from facts by the consolidator |
| Entity | person, project, place, organization | facts point to entities, so "Anna" in two chats is one Anna |

All four are replicated operations (D8). Superseding a fact keeps the old
version in history.

## Learning

- **Explicit "remember this"** writes immediately.
- **Finished conversations** are summarized into an episode, plus extracted
  facts. A novelty check skips what's already known. Cleanup waits for it:
  a chat's rolled-up activity reads (D14) and its transcript are deleted
  only after the chat was summarized.
- **Consolidation**
  - **What it does:** merges duplicates, supersedes outdated facts, resolves
    contradictions (and tells the user what it decided), regenerates profiles,
    and queues questions it can't answer.
  - **When it runs:** once a day, at the first good opportunity after an early
    morning window. That's on the server when one is paired; on a laptop, only
    when it's awake and on power or charged enough. It is never a wake alarm.
- **Expiry.**
  - Facts with an `expires` date rank lower once it passes, but stay
    searchable.
  - Event-type facts get their expiry from their date.
  - Facts without expiry slowly lose rank when they haven't been confirmed or
    used for a long time.
  - A cleanup model judges what to delete.
- **Sensitive facts** (health, beliefs, judgments about other people) are
  saved automatically but scoped to local models only, unless the user widens
  the scope.
- **Review digest.** A periodic "what I learned" list. Every line can be
  corrected or deleted in place. Corrections count as the strongest signal for
  the next consolidation.
- **Questions** she can't answer from memory go into a small queue. She asks
  them at most about once a day unprompted, or when the user opens the queue.
  Unanswered ones decay, and dismissed ones never return.

## Recall

- Hybrid search: embeddings plus keyword index, fused.
- Filtered **before** ranking by validity, expiry, project and scope, so
  excluded items never reach a model.
- Profiles are always in context; facts and episodes are retrieved.
- Embeddings are computed per device with that device's model and never
  synced. Changing the model re-indexes locally.

## Seeing and correcting memory

- **The Memory page** uses the same search as the agents, plus filters: kind,
  entity, project, date, expired, sensitive.
- **Each fact shows** its source and history ("known since", "superseded
  by"). Facts can be edited, deleted, or "corrected in chat" (opens a chat
  prefilled with the fact).
- **Chat cards** show every recall and save (see [chat.md](chat.md)).
- **Markdown export.** An optional, read-only folder export (one file per
  profile, plus facts by entity) for reading or grepping. The sync log stays
  the source of truth.

## Knowledge (folder search)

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
