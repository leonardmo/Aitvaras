# Devices, pairing and signing in

Catalog: sections "Settings" (the device pages) and "Signing in an
agent". Behavior: `docs/features/devices-and-sync.md`.

Devices live in Settings, one page each; the old Devices page in the main
window goes away.

## A device's page

Groups, top to bottom, each only where it applies:

1. **Name:** what the user's devices call it. Empty: the name it has in its
   system's settings, never a model number where there is a better one. A new
   name reaches every device with the next sync.
   **Version:** an update and its button, "Update on its own".
2. **Agents:** each account, and Sign In… when signed out. With
   none, "No agents yet" says that chats need one, unless a local model there
   can run them or a model server just doesn't answer.
   Then **Pi**, which comes with Aitvaras and needs no sign-in: its version and
   "Comes with Aitvaras, for local models.", or that it is missing from Aitvaras
   on that device. On This Mac its row has Licenses…, a sheet with the license of
   Pi and of everything compiled into it. The phone shows no licenses, because
   it carries no Pi; a server keeps them in a file next to its own.
   **Code servers:** the GitHub CLI ("For pull requests and private repositories")
   and the GitLab CLI ("For merge requests and private repositories"), each only
   where it is installed, with its sign-in. On the Mac a group of its own, on the
   phone rows after the accounts, where a group of one row would be lost.
3. **Agent versions:** which Claude Code and Codex chats there run, see below.
4. **Model servers** and **Web search:** see below.
5. **Notifications.**
6. **May use “Home server”** ("May use this Mac" there): see below. Then where it
   is reachable.
7. **Files:** what waits for that device, what it got, and its switch: see
   "Files between devices".
8. **Activity:** Clear entries older than, Clear…. On every device that keeps a
   log and that this one may use. It asks first, in the words of that device's card.
   The question waits while the page is closed. A yes that doesn't arrive leaves it
   and says why; a Cancel closes it either way.
9. **Unpair…** (destructive, asks first); not on this Mac.

Offline: a bar says since when, and its settings are greyed.

## May use this device

Which of the user's devices may run something there (D35). One row per device,
this one first and named "This Mac" or "This phone", with Always or Never (a
switch on the phone). The words are the core's, the same in both apps.

- **Always:** "Can run chats, change settings and answer questions there."
- **Never:** "Can sync and read chat copies, but can't run anything."
- **A greyed-out Never says where to go, by name:** "Allow this Mac on Phone or
  Tablet: Settings → Home server." It names only devices that can say yes. A
  Mac that is used can always say yes itself: "on Work Mac itself". For a server
  without any such device: "Allow this Mac on Home server with the command
  below.", and `aitvarasd allow` with this device's ID to copy.
- **Why,** in the same place: "So a new or hacked device can't give itself
  access."
- **Ask on Phone** (with several devices that can say yes: **Ask on My
  Devices**), below this device's own row. It sends the request, nothing else.
  The row then says "Asked on Phone. Say yes there if it shows this code." with
  the code in a well, until someone answers. A no: "Turned down." and where the
  user can still allow it; it can ask again a day later. A request nobody
  answered ends after a day.
- **On the devices that can say yes:** a notification, "“Mac” wants to use Home
  server", which only opens the app, and a card that needs the user
  (`transcript-and-cards.md`) where a waiting device's card is:
  - **Title:** "Let “Mac” use Home server?". Below it: "It asks to run chats,
    change settings and answer questions there."
  - **The code** both devices show, after "Only if you just asked for this, and
    it shows this code." When another device has the same name, a second
    sentence says so.
  - **Foot:** Don't Allow and Allow… (Touch ID, fingerprint or the password).
  - Answered, ended or taken back anywhere, the card and the notification go
    away everywhere, and a late yes to it is refused.
- **Names are other devices' words.** They are one line, without quotation marks
  and shortened, so a name can't end its quotation marks and go on as a part
  of the card. The code is what tells two devices apart.

## Agent versions

Which version of Claude Code and Codex that device's chats run, and Aitvaras's
own copies of them (D37; `docs/features/agents.md`, "Aitvaras's own copies of the
CLIs"). One row for each CLI that has an account there; the version isn't
repeated at the accounts. The words are the core's, the same in both apps, for
this Mac and for a paired device.

- **Label:** the CLI. **First line:** the version and whose it is: "Version 2.1.0.
  Aitvaras's own copy." or "Version 2.1.0. The one you installed."
- **Second line,** the first of these that applies:
  - a card waits: "Waiting for your approval." The card itself is in the row, as
    for a sign-in from another device. On this Mac the click is the approval.
  - an update runs, with a spinner: "Downloading the new version…", "Checking that
    the download is genuine…", "Starting the new version…", "Checking that it is
    signed in…", "Reading its models…", "Checking that it still asks first…"
  - the last one failed, in the warning color: "The update didn't work." and why.
    The version in use stays. After a failed Go Back it is "Going back didn't
    work.", and the button stays Update.
  - chats run another version: "2 chats still run another version. They switch with
    their next message."
  - "Version 2.2.0 is available." or "Up to date."
  - the newest version isn't known: "Couldn't look for a newer version, because the
    official source didn't answer." Opening the page again later looks again.
- **Buttons:** **Update** when there is a newer version, **Try Again** after a
  failure, and in the menu (•••) **Go Back to 2.0.0** while the version before is
  there and older. None while an update runs or its card waits.
- **An older Aitvaras there** can't do this: "Update Aitvaras on Home server first.
  Then it can update Claude Code from here." No button.
- **Why it failed, in plain words:** no answer from the source (check the network),
  an interrupted download (goes on from where it stopped), not genuine (deleted),
  not enough space, or which test the new version failed.
- **Add Agent…** for a CLI that isn't there: "Claude Code isn't on Home server yet.
  Aitvaras can get its own copy from Anthropic." with **Install**, the same second
  line while it runs, and then Add. A device with an older Aitvaras keeps the
  command to copy.
- Opening the page asks the source for its newest version, at most once a day.
- The phone shows the same rows on the page of each device it may use. Update and
  Try Again are in the row; a tap on a row with a version to go back to opens a
  sheet with **Go Back to 2.0.0**.

## Model servers

The servers on that device whose models its chats can use
(`docs/features/local-models.md`, "Model servers"). The group is there where Pi
came with Aitvaras. One row each:

- **Label:** the name. **Hint:** what it is and how it stands, then the address:
  "Ollama, 4 models, http://127.0.0.1:11434". While it doesn't answer, why, in
  its place; the first time "Checking…".
- **Counts as cloud:** a second sentence in the hint, and where the user's word
  can change that, a button **My Own Machine…**. It asks first: "Does “Name” run
  on your own machine?", with what follows from it (its models count as local,
  so they can get sensitive memories) and when to say no (it passes requests on
  to a service). The button in the dialog is **Yes, It's Mine**.
  - confirmed in another network: "Counts as cloud in this network."
  - on the internet: "On the internet, so its models count as cloud." No button.
- **Menu (•••):** Remove…, and for a confirmed one **No Longer My Own Machine**.
  Removing asks first and says that its chats stay and need another model.
- **Last row:** **Add Server…**, a sheet with the address and an optional name.
  Its hint says what works: "Ollama, LM Studio, llama.cpp or another server with
  an OpenAI-compatible address." What is wrong with an address shows in the
  sheet, which stays open.
- **A running Ollama** on a device's own usual address is in the list without
  setup, once. Removed, it stays away until the user adds it.
- The phone shows the group on the page of each device it may use. A tap on a
  row opens a sheet with what the Mac has in the menu and the button.

## Web search

The search service that device's chats on local models use
(`docs/features/local-models.md`, "Web access"). The group is where Model servers
is, below it, with one row:

- **None yet:** "No search service yet", hint "Local models can't search the web
  without one. Opening pages works." Button **Set Up…**.
- **Set up:** the service's name; hint: a SearXNG's address, or "With your key".
  Menu (•••): **Change…** and **Remove…**, which asks first and says that local
  models can't search then. The key is deleted with it.
- With web access off for all chats the hint says "Web access is off, so nothing
  is searched."

The sheet, **Set up web search**:

- **Service:** a menu with SearXNG, Brave Search, Exa and Tavily.
- **Address** (SearXNG) or **Key** (a password field, the others). A saved key
  never shows again; changing a service asks for its key again.
- **Below, always:** "Searches send their words to this service." and what that
  service keeps or allows, in one or two sentences from the core, the same on
  every device.
- **Save** tries one search first and says "Checking…". What is wrong shows in
  the sheet, which stays open, and nothing is saved.
- The phone shows the group on the page of each device it may use. Without a
  service its row is "Set up web search" and opens the sheet; otherwise a tap
  opens a sheet with what the Mac has in the menu. The services are a list.

## Files between devices

Any file the user or an agent sends from one device to another (D51;
`docs/features/devices-and-sync.md`, "Sending a file to a device"). The words are the
core's, the same in both apps.

- **Group Files** on a device's page. First row: **Receive files**, a switch. Its hint:
  "From your other devices. Nothing opens or runs by itself."
- **What arrived,** newest first, one row each: the file's icon and name; below it
  who sent it, its size and when: "From Home server, chat “Garden” · 2.1 MB ·
  14:05". One that wasn't opened has a blue dot. The note of the
  sender is a second line in quotation marks.
  - **Open** is the row's button, on the phone a tap on the row. Menu (•••), on the phone a
    long press with a sheet, which a tap opens too where there is nothing to open: **Show in
    Finder** (Mac), **Save…** or **Share…** (phone), **Delete**, which asks first.
  - On another device's page the rows have only Delete: the file is there.
- **What waits for that device** is above it, on the page of the receiving device: "Waits
  for Phone", and when it can't arrive why, in the warning color: "“Receive files”
  is off on Phone.", "Phone doesn't have enough space.", "Update Aitvaras on Phone first." Then
  the button is **Try Again**. Menu: Delete.
- More than five rows: the rest behind **Show All**.
- **The notification** is "“Report.pdf” from Home server", with the sender's note or else the chat's name. Pressing
  it opens the file, as Open does. Pressing it for a file that is gone opens the
  device's page.
- **Open on the Mac** shows Quick Look, which has the system's own "Open with". It never
  starts a program from a click in Aitvaras.
- **Open on the phone** hands a copy to the app the user has for it. Without one: "No app
  on this phone opens this file." with Save….
- **Send File…** is the second row on another device's page. It picks a file of this device.
- **Send to Device…** is in the menu of a file in a project's files (on the phone a long
  press). It opens a menu with the user's other devices, on the phone a sheet. A device that isn't
  reachable can be picked too: "Away, gets it later". Afterwards the notice says
  "Sent to Phone." or "Phone gets it when it is reachable."

**An app package on the phone.** Open shows a dialog before Android's own:

- **Title:** "Install “Garden”?" with the app's name from the package.
- **Below it:** "Version 1.4, app.example.garden.", then "From Home server, chat “Garden” ·
  2.1 MB.", then "Aitvaras hasn't checked what this app does. Android asks you once more."
  Android itself says whether it replaces an app.
- **When it can't be read as an app:** "This file isn't an app that Android can read." and
  only Close.
- **Without Android's permission** one more sentence, "Android first asks whether Aitvaras
  may install apps.", and the button is **Open Settings**. Back in Aitvaras the dialog is
  still there, or Open brings it again.
- **Foot:** Cancel and **Install…**. Android asks after it.

## Add device

Two groups: paste another device's pairing link, or show one from this Mac as a
code to scan and a link to copy. A link works once, for 10 minutes, and the time
left counts down in tabular digits. Both ask for Touch ID or the password
first, so their buttons end in "…".

## A device that waits

Its own entry in the sidebar, with a page that holds one card (a card that
needs the user, `transcript-and-cards.md`):

- **Title:** "Let “Phone” join your devices?". Below it whether it has a
  screen and which device paired it.
- **The code** both devices show, large and mono in a well, after one line
  that says when to say yes.
- **Foot:** Don't Allow and Allow… (Touch ID).
- Where this device can't say yes, the card is quiet, names the devices that
  can, and has only Remove.

The waiting device shows "Waiting for your OK on Mac or Phone" with the same
code on its own page and on Add device; a removed one names the device that
removed it.
A waiting device counts in the number on the app's icon only where the user can
say yes.

## Signing in an agent

Everything about it is in the account's own row on the device's page, which
grows for it and is a plain row again after; the same on this Mac, without the
first step:

1. An approval card names the agent and the device.
2. **The site is named before the browser opens**, with when it expires. Below
   it, 16 pt apart: a code to type there, large and mono in a well with Copy at
   its right end; or a field for a code to bring back. The foot is a card's:
   Use a Code Instead alone on the left, Cancel and Open in Browser (or
   Continue) on the right.
3. A line in the row says what went wrong: it failed or expired (Sign In…
   becomes Try Again), the device didn't answer, or the browser couldn't reach
   this Mac (the code field opens). When the device couldn't tell whether the
   account is signed in, the line says why and Try Again checks again;
   "Checking…" shows only while a check runs. Signed in is the row's usual state.
4. When a signed-in account's models couldn't be read, the line says so with the
   reason ("Its models couldn't be read: the CLI exited.") and Try Again reads
   them again. On the Mac it stands beside "Signed in"; on Android the reason
   takes that line's place. The line goes when a read works. An account that
   isn't signed in only says that.

**No history.** The row shows the sign-in in progress or why the last one
failed. One that was cancelled or worked leaves nothing behind.
