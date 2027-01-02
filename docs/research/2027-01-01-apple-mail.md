# Reading Apple Mail on the Mac (2027-01-01)

For #757. Question: is Apple Mail fast and complete enough as the first source of mail, and which way in asks for
the least? Tested on macOS 27.2 with made-up mail. A real mailbox gave the same
answer; only what was learned is noted here.

## The ways

| Way | What it gives | Permission | Mail open |
|---|---|---|---|
| Mail's own files: an SQLite index and one file per email | everything Mail has downloaded | the folder `Mail` alone, if the user picks it in an open panel, or Full Disk Access | no |
| AppleScript or Scripting Bridge | the same, one question at a time | Automation for Mail. It also allows sending, moving and deleting | yes |
| A Mail extension (MailKit) | messages as they arrive or are written, for actions, blocking and encryption. No call lists or searches older mail | turned on in Mail | yes |
| Mail's App Intents | 24 actions. The two that search are hidden from Shortcuts, and no public way starts another app's action | – | – |

The extension's and the intents' limits are read from the SDK's headers and from Mail's own list of actions.

## Speed

Made-up store: 40,020 emails, short texts, no attachments, the file layout Mail uses.

| Step | Time |
|---|---|
| Copy and open the index, with what Mail hasn't merged yet | 9 ms |
| Search subject and sender of all | 6 to 12 ms |
| Find all 37,619 files | 0.3 s |
| Read and decode the text of one, right after the store was made | 0.24 ms, so about 9 s for all |

**On a real mailbox** the order stayed the same: the files were far faster than scripting Mail, for a search and for reading. Without Mail's unmerged
side file the newest emails were missing. Picking the folder was enough, without Full Disk Access, and lasted after a restart of the app. A program the app started
the normal way could list the folder, one started the way agents are couldn't. Scripting can also be very slow: another tool reports 154 s for a search in 41,000 emails
([apple-tools](https://github.com/danielhopkins/apple-tools/blob/main/docs/apple-mail-store.md)).

**A first full read and noticing changes,** which an own search index would need. Same made-up store, 37,619 emails with a file:

| Step | Time |
|---|---|
| Read and decode all texts, one thread | 4.2 s |
| The same with four threads | 1.6 s |
| Keyword index (FTS5) of all texts | 0.8 s |
| One ranked search in it | 67 ms |
| Notice that Mail wrote something, by watching the index's side file | at once, 10 of 10 |
| Then find what is new or gone by comparing all ids | 6 ms, all 19 changes found |

Made-up texts are short and use few words, so a real index is larger and slower to build. Vectors weren't measured: their time depends
on the model, and there is none in the core yet. How Mail itself writes moved or changed emails is still to be seen on a real mailbox.

## Does the same interface fit other sources?

Yes, when a source only hands over emails and changes, and search, selection and the card are in the core. From the providers' documentation, not tried:

| | One email as it was sent | What changed since | Its own search | Permission |
|---|---|---|---|---|
| Apple Mail, files | the file; attachments lie beside it | watch the folder, compare ids | none worth using: the core searches the index file | folder |
| Apple Mail, scripting | the source of a message | ask again and compare | subject and sender, not text | control of Mail |
| IMAP | fetch without marking as read (`BODY.PEEK`) | ids per folder, void when `UIDVALIDITY` changes; [CONDSTORE and QRESYNC](https://www.rfc-editor.org/rfc/rfc7162.html) where the server has them | on the server, quality differs | account password or sign-in |
| Microsoft | [MIME content](https://learn.microsoft.com/en-us/graph/api/message-get?view=graph-rest-1.0) | [delta query](https://learn.microsoft.com/en-us/graph/api/message-delta?view=graph-rest-1.0) per folder | [sender, subject, text; up to 1,000 results](https://learn.microsoft.com/en-us/graph/search-query-parameter) | `Mail.Read` |
| Google | raw format | [history](https://developers.google.com/workspace/gmail/api/guides/sync), valid for about a week, then a full read | [as in Gmail's search box](https://developers.google.com/workspace/gmail/api/reference/rest/v1/users.messages/list) | [read-only access](https://developers.google.com/workspace/gmail/api/auth/scopes); an app for the public may need a security assessment |

- **A Mail extension and Mail's App Intents don't fit:** neither hands over older mail.
- **Online sources must download** every email before the core can search its text, so a first full read there takes network time, not seconds.
- **An own index is a second copy of the mail's words** on the device. It would need the same protection as the mail: closed to agents, gone when mail is turned off.

## What else matters

- **The newest mail is in a side file** until Mail merges it. Read without that, the test missed the newest 20 emails.
  A copy of both files, opened apart, has them and can't disturb Mail.
- **The layout isn't documented by Apple.** An unknown one must be refused, not guessed. How often it changed, by guides of other
  people ([one](https://aiemaily.com/blog/where-apple-mail-stores-emails-mac), [another](https://c-command.com/spamsieve/help/how-can-i-rebuild-apple)),
  not by Apple: a new version with each of macOS 10.15, 11, 12 and 13, and the same one, V10, from macOS 13 to 27. The number doesn't rule out smaller
  changes inside.
- **Folder access by an open panel** isn't shown in System Settings, and there is no simple way to take it back
  ([Michael Tsai](https://mjtsai.com/blog/2026/04/10/privacy-t-show-intent-based-access/)). Turning mail off in Aitvaras stops its use,
  not macOS's permission. Full Disk Access can be taken back there, but opens everything else too.

## Still open

How Mail writes moved and changed emails, which columns tell trash and junk apart without a list of names, and whether an agent started by Aitvaras itself can reach Mail. The last one is a test when this is built.

## Dropped: a read-only project

*2027-01-02.* Keeping the project read-only after a chat read mail, until the user allows files, worked in small tests on macOS and
Linux. But macOS can't tighten the sandbox of a running process, so the agent would have to be started again twice, which also stops what it runs, and
builds would need a yes. Reading an email should be like reading a file, so the design doesn't do it.
