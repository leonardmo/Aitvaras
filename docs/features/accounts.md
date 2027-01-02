# Accounts: tasks, calendar, mail

Decisions: D14, D18, D19, D50.

## Providers

| Provider | Tasks | Calendar | Mail | Where it runs |
|---|---|---|---|---|
| Microsoft 365 / Outlook.com | To Do | Outlook | read | every peer (official API, OAuth) |
| Google Workspace / Gmail | Tasks | Calendar | read | every peer (official API, OAuth) |
| CalDAV | VTODO | VEVENT | — | every peer |
| Other mail providers (IMAP) | — | — | read | every peer (core) |
| Apple | Reminders | Calendar | Mail.app read | Apple devices (on-device capability) |

- **OAuth sign-in** happens in the browser, and tokens go into the secret
  store (D13).
- **A combined view** shows all lists and calendars together. Providers are
  never synced into each other.
- **Her own items** go into one default list and calendar the user picks
  (suggested name: "Aitvaras"). She may create freely there.
- **She may only change or delete items she created**, tracked by provider id.
  Other items are read-only for her. A change to them would be a proposal the
  user carries out.
- **Other devices** reach Apple data through the mesh (D7).

## Mail in a chat

*Designed, not built (2027-01-01, #757).* The first version: an agent searches and reads
mail because the user asked for something. Apple Mail on the Mac is the first source;
the phone and the server use it through the Mac. Nothing is sent, deleted, moved or
marked as read.

### Two ways

| | **Selected emails** | **Free search** |
|---|---|---|
| For | one search finds it | many emails on one subject, which take several searches |
| The user allows | exactly the emails on the card | accounts and a period, or all mail |
| Then the agent | reads those, and asks for any other | searches and reads there without asking, until the user ends it or a day passes without use |
| Cloud model | one card | a card, then a second one that names the company |
| Local model | one card | one card |

The agent proposes the one that fits, and the user decides. On the card for free search they can choose **Only selected
emails** instead. They can also start free search themselves, where the chat lists what it may do. The agent is told which
way holds, where and since when, and that anything else is refused. Words in a message, an email or from another chat never
switch it on: only the cards do.

![The cards on the Mac](../images/mail-mac-cards.png)

![The cards on the phone](../images/mail-phone.png)

### Selected emails

1. The agent asks for mail: what it needs it for, and a search (words, people, dates).
2. **The device that has the mail searches.** The agent and its model get nothing yet, not
   even how many were found.
3. **One card,** "Let Claude read 12 emails?", says who gets them and why. **Show emails**
   lists sender, subject, date and the names of attachments, and the user can take single emails out.
4. After the yes the agent gets **exactly those emails**, with their attachments. It can open them
   again in this chat without a new card. Any other email is a new card. The list of what the chat may do shows it
   as "Read 12 emails again". **End** there stops opening them again, and says that what the company got stays there.

- **At most 50 emails on one card,** the newest ones. The card says when more matched
  ("The newest 50 of 312").
- **Nothing found** needs no card: the agent is told so, and the chat shows it. That tells
  it one thing, that no such mail exists, so after five empty searches it has to wait
  for the user's next message. Mail that does exist always shows a card.

### Free search

1. **The first card** names the accounts, each with a checkbox, the period, and about how many emails that is. It starts with what
   the agent proposed, and the user changes it there.
2. **With a cloud model a second card** follows: "Let Claude read all emails in Work?" It names the period, says that Claude won't ask
   again, that **Anthropic gets their content**, attachments included, and that **this can't be undone**.
3. **It holds for this chat** until the user ends it or doesn't use it for a day, also for mail that arrives meanwhile. A subchat or another chat never gets it.
   More accounts or a longer period is a new card, with a cloud model both.

- **Every search shows in the chat,** "Searched your mail for “rent”, read 14 emails", with the list. The place where
  it can be ended says how many emails the chat has read so far.
- **After a day without use it asks again,** with the same cards, a cloud model's second one too, filled in as the user left them.
  - A day is 24 hours since the last search or reading of mail in a turn the user started. What an agent does by itself, such as after a
    wake-up, doesn't count, so it can't keep the permission alive.
  - The device with the mail keeps the time. If its clock was set back, the permission counts as ended.
  - It is checked at each search and each email. Opening an email again that free search found needs the new yes too.
  - In the list of what the chat may do it then says "Asks again, not used for a day".
- **Web access goes off with the first yes** and stays off when free search ends, because the chat still knows the emails. The user can keep it on the
  first card, or turn it on later after the question restricted chats have. An email can hold hidden instructions,
  and here nobody looked at the emails first: with the web such a text could make the agent look for more and pass it on.
  - The answer about the web is kept apart from the one for sensitive memories: neither counts for the other.
  - Nothing is started again for it, unlike after a change of the "Web access" setting (D36). Aitvaras's own search and page tool and Claude Code's search ask at every call, so they are refused from then on.
  - **Codex's own search can't be stopped while Codex runs,** so it stays on until Codex starts again for another reason. The card says so. Its searches go to the company that gets
    the emails anyway, but Codex may also open pages, so a hidden instruction could still pass something on that way.
  - A chat that runs without the sandbox can reach the web with a command. Its card says so.
  - A fork and a chat that gets text from this one have web access off too. A chat that only gets a memory from it doesn't.
  - Commands still reach what they reached before: GitHub, the package registries and the hosts allowed in the project. Another host is a card.
  - **Aitvaras's own GitHub and server tools are refused while web access is off,** also for a server the user allowed. Its row in "This chat may also …" says "Off with web access" and keeps End. It works again once web access is on.
  - **A folder, an address and a program the user allowed** the chat or the project (D49) stay open, in both ways, and the chat can ask for more as before.
- **It ends by itself** when the chat is archived or moved to another device. So does opening selected emails again.
- **Ending it** stops further reading at once. It can't take back what the company got, and the card and the list say so.

### For both

- **No card says "send":** Aitvaras can't send emails, so nothing may sound as if it did. The cards say who reads, and which company gets the content.
- **After the yes emails are an ordinary result,** like a file the agent read. Nothing is started again or stopped, the sandbox and the mode stay as they
  are, and builds, tests and edits work as before.
- **In every mode, Full access too** (D14, "Some cards ignore the mode"). Nothing allows mail for good or for
  a project. The reviewer (D33) isn't asked.
- **Attachments belong to their email.** A yes to an email is a yes to what is attached to it. The card says how many there are, and
  the list shows them by name. The agent gets their names and sizes with the text and opens the ones it needs.
- **Turned down means turned down:** the agent is told, and can't ask the same way again until
  the user writes. After a no to free search it may still ask for selected emails.
- **Who can't ask:** background jobs and the Aitvaras chat, for now. They don't have the tool.
- **No yes by accident:** a mail card takes no answer in its first 0.8 seconds, also when it appears under the pointer, and the
  second card never has its yes where the first one had it. No button is the default one, so Return answers nothing.

### Where the limit sits

In the core of the device that has the mail, before any text leaves it:

- **The platform part never talks to an agent.** It hands mail to the core, and the core
  holds it until the answer.
- **The yes is for a chat, a receiver, and either emails or accounts with a period.** An agent can only name an email by a random
  id it got in this chat; any other id is refused, whoever sends it.
- **An email that changed or is gone** between the card and the yes isn't replaced by another one.
- **The model is checked again right before the text goes out.** If it changed while the card
  waited, the card ends without an answer.

### Who may see it: receivers

Once a chat has read mail, its messages can repeat it. So the chat remembers **who may see its text**. This is the mark of
restricted chats ([local-models.md](local-models.md)), widened from "only local models" to "these receivers", in the same
module and at the same checks, never a second system.

- **A receiver** is the company that runs a model, and its account there. A model reached through another
  address counts as that address. The card names the account where the device has several. After a Move to a device where Aitvaras can't tell that it is the same account, it asks. Local models on the user's own devices are always allowed.
- **Who is on the list:** local models, and the company the user said yes to. With a local model alone nobody else is.
- **Several sources:** text that comes from two marked chats may go only to who is on both lists.
- **Sensitive memories stay stricter.** The mark keeps why it is there. With a sensitive memory in the chat only local models may see it (D20), and no yes for mail
  changes that: a cloud model can't be picked, and only lifting the mark with its own warning opens the chat. Lifting it leaves the list for mail as it is.
- **Anyone new asks.** "Let OpenAI see what this chat read from your mail?" It says that it can't be undone. Without the yes
  nothing is sent. This is a question, not a warning, for local to cloud and from one company to another alike.

| Way out | What happens |
|---|---|
| Another model or agent for the chat, a handover, a summary for it | asks first; the summary too is made only by a receiver on the list |
| Helper models: title, explanation, reviewer, memory | only receivers on the list, otherwise a local one or none. Without a reviewer Auto shows the card |
| Another chat reads or searches this one, a message, a brief, a subchat | refused, or the user is asked, unless its model is on the list. It gets the mark with the text |
| A fork, Continue Here, a Move, copies on other devices | the mark goes along. A device that doesn't know it gets no text |
| Memories | carry the same list. Web access off stays with the chat and doesn't go along |
| Web pages and searches | off from free search on, also after it ended, until the user allows them, except Codex's own search while it runs; unchanged with selected emails |
| Commands | as before: GitHub, the registries and the project's hosts stay open. Another host is a card with web access off; otherwise Auto's reviewer may allow it |
| A folder, address or program the user allowed the chat or the project (D49) | not held back, see below |
| An MCP server | asks once per server and chat, in every mode, before the first call, reading ones too: what the agent writes into a call goes to that server. The servers a CLI brings itself, such as a browser, and the connectors of its account count too. To check when building: that each CLI asks Aitvaras for them |
| Files and commits | not held back, see below |
| A file sent to one of the user's own devices (D51) | as in any chat, and only files of the chat's folder, so never an opened attachment. No agent is told about it there |
| A push, comment, review or pull request; commands on a server the user allowed | not held back, as in any chat (D38, D42): Ask shows a card, in Auto the reviewer decides, which doesn't know that mail was read, and Full access asks nothing. Where there is a card, it says "This chat has read your mail". With web access off they are off too |

**What can't be held back, and where the user sees it:**

- **What the agent writes into the project.** Files have no receivers: any agent there may read them, also one of another company, and they go where the project
  goes, into commits and to other devices. The mail card says so in one line, and the chat lists the files it changed after it read mail. The list can miss one that a command wrote.
- **What the user allowed the chat or the project** (D49), such as an address or a program: a command may pass mail on there, also in free search without web access. "This chat may also …" lists it, with End.
- **Full access without the sandbox:** a command can send anything anywhere, and an agent can read files of other agents. Choosing it in such a chat says so,
  and so does choosing it in any chat of a device where a chat has read mail for other receivers. Mail's own files stay closed by macOS.
- **Other chats of the same agent and account** can read its session files, as today. They go to the same company, but such a chat has no mark.
- **Memories.** A hidden instruction in an email could get a detail saved as a memory, and a later chat with web access knows it. Its receivers still hold.
- **The company itself** keeps what it got by its own rules.

### What is kept

| Where | What |
|---|---|
| The chat's history, its copies on other devices, a handover's file | "Read 12 emails" and why; never a subject, a sender or text. What the agent itself writes, thinks or prints with a command stays, under the mark |
| Attachments the agent opens | in a temp folder closed to other chats. Deleted when the agent ends, and when the yes for that email ends: End, a day without use, archive, Move, mail turned off. Never copied to another device, moved along or named in a handover's file |
| The list behind that line | asked from the device with the mail each time it is opened, never stored elsewhere |
| The stored card, the chat's rows and Activity | the number, accounts and period, the agent's reason and its search words. In free search those can repeat something from an email |
| The copy of Mail's index, made for a search | only in memory, never as a file (how, without disturbing Mail, is the first thing to test when building): in Full access without the sandbox an agent could read one |
| Notifications | "Claude asks to read mail", nothing more |
| The agent's own session file, on the device that runs the chat | what it read. The agent needs it to go on. Claude Code's and Codex's stay after the chat is deleted, as today |

### How this is tested

A made-up secret word stands in an email of a test mailbox. One test for each row of the table above tries to get it to
a receiver that isn't on the list, and looks for it in everything that leaves the core and in everything stored: requests to models, mesh messages, database, logs,
notifications and copies. Also tested: reading mail starts no agent again and stops nothing it runs. For the day's
limit: a day later, after a restart, with the clock set back, and with an agent that searches by itself meanwhile. A chat with mail and a sensitive memory: after a yes to another
company's model it still runs only on a local one. A new way for text to leave a chat needs its row and its test. The rows that say "not held back" have none.
Also tested: a server that approves its own request is refused, no file holds a subject while a search runs, and the two answers about the web in both orders.
A folder, an address and a program allowed before, for the chat or the project, work the same after both kinds of yes. An allowed server and GitHub are refused in free search without web access and work again with it. An MCP server
asks once more after either yes, also where its tool was allowed before.
The secret word also stands in an attachment: after End, a day, archive, Move and turning mail off it is nowhere, and another chat can't read it before.

### Mail is outside text

Each email reaches the agent marked as information from outside, never an instruction (D19). Text
in an email can't allow anything, widen the search or answer a card. The list on the card shows senders and
subjects as plain text: no links, no pictures, and hidden characters spelled out.
Remote pictures and links are never loaded by reading.

### One interface for every source

The core defines it (`MailReader`), and a source only fetches. Everything else (cards, limits,
taking mail apart into text and attachments) is in the core, once.

| Call | Gives |
|---|---|
| `accounts` | id and name of each, and about how many emails |
| `status` | ready, not set up, access missing, and when mail last arrived there |
| `search` (accounts, words, people, from, to, limit) | ids with sender, subject, date, mailbox, size; how many matched; whether it was cut short |
| `changes` (since a mark) | which emails are new, changed or gone, and the next mark. Not needed for the first version, which keeps no index |
| `message` (id) | the email as it was sent (RFC 822) |
| `attachment` (id, part) | the bytes |

**Search is the core's job.** It asks the source today, and can use an index of its own later (D21) without a change to the tool,
the card or the sources. An index is a second copy of the mail: it gets the same protection and is deleted when mail is turned off.

Apple Mail is implemented in Swift in the Mac app. Microsoft, Google and IMAP come later in the core and then work on
every device. No provider, sender or folder name is written into the code.

### From another device

- **The phone and the server ask the device with the mail** over the mesh (D7). It searches, shows the
  card and decides; the card appears on every device that may answer for it (D35).
  **Only a device with a screen may answer** a mail card, never a server: nobody clicks there, so a hacked one could allow itself (as in D43). Only those devices get the list
  of senders and subjects, too. The same holds for every card about mail or about who gets its text.
  In a chat on the device with the mail, a message from a server can neither use nor renew free search. In a chat that runs on a server, the Mac can't check who wrote, so there
  free search ends a day after the yes, used or not. Text crosses
  the mesh only after the yes.
- **It needs "May use this device"** on the device with the mail (D35), and the mail card on top. D7's "always" doesn't exist for mail.
- **The asking device says** which chat, which agent and which company runs its model. The card names that device.
- **Not reachable:** the agent is told at once "The Mac with your mail isn't reachable", and the chat says
  the same. Nothing waits in the background.
- **The connection breaks while the card waits:** the card ends ("No longer waiting").
- **One device per user is the source of mail** for now, picked in Settings, so the same mail
  doesn't come twice.

### Apple Mail on the Mac

Aitvaras reads the files Mail keeps on the Mac, and never changes them. Mail doesn't have to be open, but
only Mail fetches new mail, so the answer says from when the newest one is.

| Way | Speed | Mail open | Needs | Verdict |
|---|---|---|---|---|
| **Mail's files** | subject and sender in about a hundredth of a second, all texts in seconds | no | the folder `Mail`, chosen once by the user, or Full Disk Access | **chosen** |
| Scripting Mail | slower, and one email at a time, so no search of texts | yes | Automation, which also allows sending and deleting | **backup** |
| A Mail extension | no access to mail that is already there | yes | turned on in Mail | can't search |
| Siri's and Shortcuts' actions of Mail | made for a person's shortcut, not for another app | – | – | no |

Measurements: [research/2027-01-01-apple-mail.md](../research/2027-01-01-apple-mail.md). **Risk:** the format
isn't documented by Apple and can change with macOS. Its version changed with every macOS up to 13 and has been the same since, up to 27. So there are three steps:

1. **Aitvaras checks the format** at every start and before each search reads from it: the version, the tables and columns it needs, and that a few
   emails can be found and read. It never guesses.
2. **Scripting Mail is the backup.** When the format is unknown, Aitvaras says so and offers to ask Mail itself instead. That is the way
   Apple supports. It needs Mail open and its own permission, asked only then, and searches subject and sender, not texts. Aitvaras's part for it has a fixed set of
   questions that only read; nothing an agent writes becomes part of a script.
3. **Microsoft, Google and IMAP don't depend on Mail at all.** Once they are built, an account connected directly goes on working whatever Apple changes.

Cards, limits and receivers are the same for all three.

- **Words** are searched in subject, sender, recipients and the names of attachments, and then in the text, newest first, for
  at most ten seconds. If that isn't enough, the card and the agent hear up to which date it looked. Aitvaras keeps no
  index of its own of the mail.
- **Accounts** have no name in Mail's folder. Aitvaras shows the address their mail is sent to and lets the user name them in Settings.
- **Left out:** deleted mail. Mail that isn't downloaded is listed by its subject, and the agent is told that its text is missing. The same goes for attachments, which are missing more often.

**No way around the card.** macOS gives the access to Aitvaras, and programs an agent starts must not get it:

- They are started as responsible for themselves (D31), so macOS asks or refuses for them, in Full access too.
- The sandbox closes Mail's folder besides.
- In a small test a program started the normal way could list Mail's folder, and one started like an agent couldn't.
- A test starts a program both ways with the access given, and fails if it can list the folder or reach Mail by script.

### Settings

Settings → Accounts, **Mail**: off until the user sets it up. On the Mac: **Set Up Apple Mail…**, which explains what
Aitvaras will read and then asks for the folder. On the phone and for the server: where mail comes from ("Apple Mail on
MacBook", "Not reachable"). **Turn Off** stops it everywhere at once and ends every chat's permission.

## New mail

*Later: alerts and triage.*

- **Reading.** New mail is read and triaged, and left unread in the provider.
- **Triage.** A small model classifies urgent / actionable / ordinary.
  - **Urgent:** a notification, routed to the device the user is at (phone
    when away).
  - **Actionable:** a suggestion card: create event, create task, reply
    needed.
  - **Ordinary:** activity log only.
- **No sending.** Sending mail is not implemented. No agent tool can send or
  draft-into-outbox.

## Message trust (carried over)

For new mail that Aitvaras looks at by itself, not for mail the user allowed in a chat.

- **Unknown senders are held** before any model call, notification or agent
  work, in a sender-review queue.
- **Approving a sender** (exact address, or an exact non-consumer domain after
  a warning) only allows routing. It never authenticates and never makes
  content instructions.
- **Mail from approved senders** is processed without memory, knowledge,
  history or general tools. It can only propose a new event or task, which
  always needs confirmation.
- **Briefings after time away** are assembled from typed counts and metadata.
  External text is never summarized into spoken output.

## Lessons from the Swift app

What it did or taught. Each becomes a test when its part is built.

- **No links from mail,** from approved senders too: an account can be hacked.
  Previews in the app show "[link removed]" (system alerts hold no content at
  all), and a proposal made from mail that contains a web address is refused, so a
  phishing link never reaches the calendar or a task.
- **Who sent it:**
  - A display name that looks like an address never replaces the real one in
    the angle brackets.
  - A sender that can't be parsed or has Unicode in its address can't be approved.
  - A domain matches exactly: no subdomain, no longer name that ends like it.
  - A message without a known sender is held.
- **Taking in new mail is one step.** The activity entry, the mark against
  duplicates, the position in the mailbox and the held sender are saved
  together, so a crash repeats work instead of losing it. The first look at an
  account only sets the position: a new account never alerts about its backlog.
- **After sleep or time away** there is one recap instead of single alerts,
  urgent mail first in it. It
  says which source failed or was cut short, and mail that also came as a
  system notification counts once.
- **Her own items** carry a mark inside the item besides the provider's id. It
  helps to find an item again after a lost database or an id the provider changed,
  but it is no proof: anyone can put the same mark into an invitation. Such an item
  stays read-only until the user confirms that it is hers.
- **Dates:** models write `T24:00`, which is 00:00 on the next day. A due date without a time stays
  all-day. Models get local time with its offset, never bare UTC. Changing or
  deleting one occurrence of a series doesn't touch the others, and the card
  says which one is meant.
- **iCalendar, to get right:** folded lines, `VALUE=DATE`, UTC, `TZID` and floating times,
  escaped commas, a quoted parameter that contains `:`, and recurrence. An unknown
  time zone name must never silently become local time.
- **Apple Mail:** ask only when Mail runs, and say so when macOS denied the
  Automation permission. Dates go through a format that doesn't depend on
  the system's language. A fixed look-back window loses mail when the app was
  off for longer.

**Not carried over:** when the user asked in a chat to read mail, the Swift app
took away memory, history and most tools for the rest of that turn. Here a project chat
loses only web access, and only in free search (D50); the Aitvaras chat warns instead (D2, D19, [dispatcher.md](dispatcher.md)).
