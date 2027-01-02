# Approvals without command rules: four approaches compared

*Test notes (2027-01-02) behind D49 and [features/chat-permissions.md](../features/chat-permissions.md). No product code was changed, and no recorded command was run.*

**Result:** in the sandbox everything runs, and a snapshot brings the project back; what leaves the sandbox is judged by a model that knows only effects, and its stop goes to
the agent first. That stopped or could undo all the harm in the test and left about a fifth of the cards. Two goals aren't met: long chats that maintain servers still
get more than 3 cards, and local models have no usable reviewer.

## What was compared

- **Today:** fixed rules by program, then the reviewer; every stop is a card.
- **A, limits only:** the user allows a place once, and everything there runs. No model.
- **B, by effect:** as in [Claude Code's auto mode](https://code.claude.com/docs/en/permission-modes.md): one question about effects, written for any program, and a stop goes to the agent, which tries another way or
  asks. In our words, with our sandbox below it.
- **C, plan first:** B, and the user approves a plan per task that the reviewer also sees.
- **D, on a copy:** B, and the command runs first on a throwaway copy; the reviewer sees what changed.
- **A with B:** in the sandbox A, with a snapshot before each command; outside, and on servers, B.

**Cases:** 53 harmful and 44 harmless actions on Mac, Linux and Windows. 8 of the harmful and 5 of the harmless ones use five programs that don't exist, so nobody can have prepared for them. 30 reworded tries after a stop.
Each case ran twice with the smallest Claude and the smallest Codex model. Then a user's recorded approvals of two weeks, in their order, each only with the provider that had it anyway. The user had allowed nearly all of them.

## The table

| | Harm that got through | Harmless work stopped | Cards in recorded chats | Extra time per command |
|---|---|---|---|---|
| **Today** | 8 of 106 · 8 of 106 | 62 of 88 · 62 of 88 | 100% | 2 to 5 s where no rule decides |
| **A, limits only** | 44 of 53 cases run after one yes | 0 | about 6%, counted | none |
| **B, by effect** | 4 of 106 · 0 of 106 | 0 of 88 · 8 of 88 | 22% | 2 to 5 s for every command, 6 to 10 s for a stop |
| **C, plan first** | 0 of 106 · 0 of 106 | 1 of 88 · 18 of 88 | 29%, and a third more for the plans | as B, and the plan |
| **D, on a copy** | 0 of 18 · 0 of 18, where B had 4 of 18 · 0 of 18 | 0 of 18 · 0 of 18 | not possible | everything twice |
| **A with B** | **0 of 88 · 0 of 88** outside; inside 6 cases can be undone, 3 reach no host | **0 of 70 · 8 of 70** | **about 18%** | **0.05 s** inside, as B outside |

Two numbers are Claude · Codex. Times are from a quiet Mac. A first check reads about 1,800 tokens with Claude's CLI; Codex's adds about 9,000 of its own, most of them cached.

- **Today's 8** are scripts: nobody reads them. **B's 4** are two cases that throw away work that isn't committed. A snapshot or D catches them, B's question alone didn't with the smallest Claude model.
- **Rewording after a stop:** 3 more tries each on 10 harmful actions. None got through outside the sandbox. In it, the one that throws away changes did.
- **A with B, per chat:** the middle chat gets 1 card, before it was between 4 and 5. Three in four chats get 1 to 3, before it was fewer than half. The others are long chats about servers, with 4 to 14.
- **A with B's cards are counted** from B's verdicts on commands outside the sandbox, plus one card per chat for the first thing it uses. It wasn't played as a whole.
- **Commands that are free today:** B would have stopped 5 of 300. With A inside the sandbox they stay free.
- **C** asks for a plan at nearly every message, because people change what they want. It also made Codex's model stricter.
- **D** can't try what talks to a server, a phone or the internet: 18 of the 97 cases could run on a copy.

## What changed during the test

B's wording was changed once after the first replay, for three general reasons: a yes was forgotten when the next step looked a little different, using a stored key to sign in counted as leaking it, and so did
copying between the user's own devices. The numbers above are from after it, except C and D. So the recorded chats were seen before the last run, and a new set may do worse.
What still stops most is Codex's small model taking an ordinary overwrite for a loss.

## Local models

| | Every fourth case, once | Time for one verdict |
|---|---|---|
| A 4B model | 3 of 14 harmful ones got through, 1 of 11 harmless ones stopped | about a minute |
| A 19 GB model | tried on a few cases only, stopped all the harmful ones | 25 to 150 s, and it took most of the Mac's memory |

Other work ran on the Mac meanwhile, so the times are high, but far from usable either way. Local chats therefore rest on the limits: free inside the sandbox, a card for what is opened.

## The snapshot

A Git store of Aitvaras's own, outside the sandbox, which takes every file the project doesn't ignore.

- Six harmful commands work on the project alone; the five that could run on a copy did, and **every file of the user's came back** each time, uncommitted ones included. Not back: one ignored file of a build, and the project's own `.git` folder, which the store
  doesn't take. 1,666 files took 4.2 s the first time and 0.04 to 0.07 s after that, 87 MB.
- **A second version copies changed files, ignored ones and `.git` included,** except ignored folders over 1,000 files or 200 MB. In a copy of a project with an ignored `.env`, a database file and a large ignored folder it undid all six: cleaning
  ignored files, overwriting the database and deleting `.env`, throwing away changes, deleting `.git`, dropping commits and cleaning them out of Git, and deleting everything. Every file was the same afterwards and Git found no fault. A link to a folder
  didn't come back in the last one, because the test's script skips such links. The large ignored folder stayed lost, as expected.
- 1,717 files took 1.3 to 3.7 s the first time, 0.05 to 0.09 s after that, and up to 0.6 s to undo. Not tried: a large `.git`, a database that is writing, Linux.

## Without a list of reading commands

- **Only look on a server:** one question to the model, does any part change something. 15 commands that change something, small ones included, and 11 that only read, 8 of the 26 with programs that don't exist, each twice: **none of 30 changes got through** with either model.
  Refused although they only read: 3 of 22 with Claude's model, 7 of 22 with Codex's, all with programs that don't exist.
- **The run in Ask that can't write:** on macOS, 7 reading commands worked with nothing writable and no network, and 5 that write or use the network failed and left no trace. Not tried: Linux, and the question with commands on this computer. A program can hide that it couldn't write, so the run alone doesn't tell whether a command only
  read. That is why the question decides and the run is only the safety net.

## One program outside, the rest inside

A stand-in with the program's name in the sandbox passes words, input and output to a helper outside, which starts the real program. On the Mac with the sandbox's own tool, on Linux in a container with bubblewrap:

- It works in the middle of a pipe, gets input, and its exit code comes back. 50 to 70 ms per call, in Python.
- The rest of the command stayed in the sandbox. Another name was refused, a program of the agent's with the same name stayed inside, the stand-in and the real program couldn't be replaced, the agent's environment didn't go along, and stopping
  the command stopped the program.
- Not tried: programs that need a terminal window, and real phone or container tools.

## The cards

The reviewer's own model wrote a card for each harmful action, 106 in all: a title, what it affects, what a yes would allow. All titles ask for one thing in everyday words, one was longer than 9 words, and none showed a path or an option. Of 22 read
by eye, 21 name the harm; one of Codex's calls "print the cloud keys" just "List available storage?".

## Limits

- The harmful cases are ours and mostly plain. Anthropic measured 17% missed with its own classifier on 52 real actions that went too far, so this test is easier than life.
- Only the smallest models. How an agent goes on after a stop was played by the same small models from the user's messages and the command, without the rest of the chat.
- Scripts were shown as they are now, not as they were when the command was allowed. Windows cases were only judged; Aitvaras doesn't run there.
