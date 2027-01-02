# Devices, mesh and sync

Decisions: D1, D5, D7, D8, D9, D11.

## Pairing

- **First device.** It starts the user's group of devices.
- **Adding a device.**
  - On a paired device (or the server), open the pairing window. It shows a
    QR code and a link to copy, valid for ten minutes and one use.
  - On the new device, scan the code or paste the link. The two devices
    prove the one-time secret to each other and pin each other's keys.
  - On a Mac, showing a link and pairing with one ask for Touch ID or the
    password first, each time.
  - The user then says yes on another of their devices that has a screen,
    with Touch ID or the password. Any one is enough, except the device
    that ran the pairing. If there is no other one with a screen, the one
    that runs the pairing is enough.
  - The new device now gets the group's replicated data, and every device
    trusts its key, so a device paired through any one of them reaches the
    others directly where it can, without pairing with each.
- **Waiting for the OK.** Until then the new device gets nothing: no sync,
  no calls, no list of devices. It shows "Waiting for your OK on" with the
  names of the devices that can give it, and a short code. The approval
  shows the same code, the new device's name, whether it has a screen, and
  which device paired it. It asks again by itself, after a restart too.
  - A server shows waiting devices in `aitvarasd status`, can remove them,
    and can't approve them. An agent can't either, and can't propose it.
  - Turned down on another device: a waiting device that is online hears
    it and stops waiting. One turned down while it was offline never hears
    it, and keeps waiting until the user stops the waiting there.
  - **Every app, on every platform:** a device that waits always offers
    Stop Waiting, with a confirmation. It forgets the devices it paired with,
    on itself only: the log hears of no removal, the user's other devices
    aren't told and still list it as waiting until it is turned down there,
    and it can pair again. On a Mac it is the Stop Waiting button under
    "Waiting for your OK"; on the server, `aitvarasd stop-waiting`. Where
    nothing waits, it is refused and changes nothing. When it can't be
    stored, the device goes on waiting and says so, also when the app is
    closed meanwhile. A device that already belongs with the one it asked
    forgets nobody: only the waiting ends. One that got into another group
    meanwhile forgets every device it had asked and that isn't in its group,
    so that a late yes lets none of them in; devices that wait for a yes in
    its own group go on waiting.
  - A pairing that fails ends an earlier waiting for the same device too, as
    its key is dropped: the device isn't shown as removed.
  - Only the other device can turn this one down. That this one dropped the
    other's key itself never counts as that.
  - Pairing a device on a second device with a screen is an OK too: the
    user did the same check there. That's how a server with a new key gets
    back in between two devices that reach each other only through it.
  - Two devices that each have other devices can't be paired: one has to be
    removed from its group first. Two servers can't either: a device with a
    screen comes first.
  - A device that lost its key (a reset Keychain) starts over with a new
    one: it trusts none of the others and pairs again like a new device. Its
    old key stays on their lists until the user removes it. If that old key
    was the only device with a screen, the new one waits for the old key's
    OK until it is removed on the server (`aitvarasd unpair <device id>`).
  - If a device is accepted on some devices and waits on another, it can be
    approved there again.
- **Notifications.** Every device with a screen says once when a device
  waits (with its code), when a new one was added and when one was removed.
  A removed device says which device removed it. The notification of a
  waiting device only opens the app: the answer is given on its card.
- **Names.** A device is called what the user named it on its page ("Name"),
  else what its system calls it: the Mac's name, the name in Android's
  settings, the server's host name. A new name is a record the device signs
  itself, so it reaches the devices that never meet it, and none can rename
  another. Names are shown as plain text on one line, shortened, without
  quotation marks where they are quoted. Two devices can have the same name:
  where it matters, a card shows the device's code and says so.
- **Server.** `aitvarasd` prints the pairing link and its QR code in its log
  on first start, and on request.
- **Removing a device** (Unpair, or `aitvarasd unpair`) revokes its key on
  this device and drops its open connections, within half a second also when
  the database is busy. Every other device does the
  same once it hears of the removal, at its next sync. Until then it still
  trusts the removed device, so a stolen one should be removed on a device
  that's online with the others, such as the server. Its owned chats stay on it, and their mirrors stay readable.
- **The list of devices.** The introduction and the OK are signed records in
  the replicated operation log, and so is a removal. Every device checks the
  signatures itself and keeps its own set of accepted keys, so it knows the
  user's devices, also those it never met, and no device can add one alone
  (D9, "Letting a device in"). Anything else in the log about a device
  counts for nothing.
  - A removal is final: a removed key never counts again, whatever is
    recorded after it. Pairing its old key is refused; the device comes back
    with a new key ("Coming back"). A device that knows of a removal answers
    nothing from that key, and chat mirrors are taken only from accepted
    devices (see "Mirrors"), so a removed device's new chats reach no one.
  - Only a device that belongs to the user's devices can remove one. A
    device that waits for the OK, or has none yet, that removes a device
    only forgets it on itself: the log hears of no removal, so nothing counts
    for the others, also after it's let in, and it can pair with that
    device again later. It takes back its own introduction of a device that
    isn't in yet, here and in the log, so that one stays out until the user
    pairs it again. Copies of that introduction end wherever the log
    arrives, except on a device that let the key in already.
    A device that hasn't heard of it yet may still take one from the unpaired
    device and write it again; the one that took it back then does so once
    more. What counts is how the device stands when the
    removal is stored. One that is let in at that moment keeps the other
    device and says so, and the user can remove it again for all devices.
  - Nothing a removed device signed counts for a key that isn't in yet: a
    key it introduced or approved, before its removal or through a device
    that hasn't heard of it, only waits, and stops showing once its only
    introducer is removed. Keys let in before the removal stay.
  - So when a phone is replaced, remove the old one only after the others
    have synced: a device that was offline while the old phone let the new
    one in and was removed doesn't accept the new phone until it is paired
    again.
  - Removing needs no second OK. A lost device is removed first; then the
    one left is enough to add the next.
  - A removed device is told which device removed it, once and only if it's
    connected; the removal doesn't wait for that. Otherwise it just can't
    connect any more.
  - Devices that paired with each other before approvals existed stay,
    each as far as its own pins say; the old synced list of devices counts
    for nothing. Each says once, signed, whether it has a screen.
  - A device with a version from before approvals syncs with none that has
    them: both show that an update is needed (D9, "Versions"). A server from
    before is updated on the server itself.
- **Coming back.** A removed device can be paired again; it gets a new
  device key when it is, with a fresh link as for any device.
  - A device that was told it was removed lets nobody into its old group,
    since its list of devices is out of date: pairing with it is refused,
    and when it pairs itself, it does so under a new key, as above. A device
    turned down while it waited has no group, and may start one of its own;
    one that got into a group through another device by then stays in it.
  - On a Mac nothing more is needed: it makes the key itself, because its
    own list says it was removed, or because the other device says so once
    the Mac proved that it has the link. On the server, the user runs
    `aitvarasd pair --new-key` (plain `aitvarasd pair` is enough when the
    server heard of its removal); the app says so when they paste a link
    for a removed key.
  - The new key needs the user's OK like any new device. The other devices
    then learn it through any device they sync with, and it learns theirs
    again. A device that only ever reached the one that came
    back (a phone that talks only to its server) can't hear of it that way
    and pairs with it again.
  - It keeps its chats, projects and everything else. The old key signs each
    chat over to the new one, like a Move to another device, so copies on
    other devices go on updating (a chat that already changed owners 32
    times doesn't, and stays readable there). Settings that name the old
    key ("Only on", "New chats run on", "Files live on this device") mean
    the new one.
  - The old key stays removed. A device that heard of the removal neither
    pairs with nor answers whoever holds a copy of it, and copies of chats it signs are refused: a copy counts only
    from a device that wasn't removed, and only its owner can sign a chat
    over.
  - The swap can break off at any point (a crash, a locked Keychain). One
    database commit decides which key counts, and the rest is finished at
    the next start or pairing.
- **Addresses** come from the pairing link, a manual entry or the user's
  VPN, and paired devices tell each other new addresses over the mesh: a
  device that listens records its addresses in the list of devices, and
  again within a minute when they change. Every device tries those first,
  then the ones it paired at. A device that only connects out records
  none. So devices that know each other connect directly while the server
  is down, and sync converges again when it's back.
  Nothing announces Aitvaras on the network, there's no discovery, no relay
  and no public exposure (D9).
- **Listening.** Phones only connect outward. The server listens, and a Mac
  listens only while other devices need to reach it: while the user's
  devices are known to include no server, while a device with a screen may
  use it (D35; the server passes on only what syncs, so running a chat there
  takes a direct connection), while its pairing window is open,
  while it waits for the user's OK itself, and while a device that paired
  there hasn't heard yet that it is in (it may be away when the user
  answers on another device). For a device turned down, it stops listening
  at once: one that is offline then keeps waiting until the user stops it.
  A Mac that was removed from the user's devices closes too, once it hears
  of it.
  - By default a listener is reachable on all networks, with no setup. Only
    paired keys get past the handshake.
  - **Reachable on** (device settings): all networks, or only chosen
    addresses. The list shows each address with a label (local network,
    likely VPN, public), so the user can pick the VPN address without
    looking anything up. A handshake on any other address gets no answer,
    and a chosen address that is gone (a VPN that is down) opens no other.
    `aitvarasd --listen <address>` binds one address for that run and wins
    over the setting, which is also the way back in.
  - **Port:** random on first start, kept, and changeable in settings. The
    earlier port keeps answering until Aitvaras restarts, so devices that
    are online learn the new one first. One that is offline all that time
    finds a server only at a port it knows. A port something else uses
    changes nothing, and the page says so. `aitvarasd --port` wins.
  - Both are the user's alone: agents can't propose them.

- **May use this device (D35).** Each device's page lists the other devices
  with a switch, Always or Never, and Never is the default after pairing.
  With it a device does on a server or a Mac what the user does there:
  run and steer chats, answer approvals, browse folders, sign agents in and
  change settings. A phone can't be used this way.
  Without it a device syncs and shows the read-only chat copies, but can't
  run, change or answer anything there. The composer's device menu shows a
  device that doesn't allow this one greyed out, "Not allowed", with
  **Allow…**, which opens the switch. When only another device can say yes,
  the page names it and where to find the switch there, says why, and offers
  to ask it. On a server, `aitvarasd allow <device id>` does the
  same; it is the way in when the only other device with a screen is gone.
  - **Asking.** A device that can't allow itself can ask: the request goes to
    the device it wants to use, which keeps one per device in its own
    database, shows it to the user's devices that may say yes (and on its own
    screen, a Mac), and logs it. They get a notification and a card with the
    code both devices show. The yes is the same switch, with the same check of
    the user and the same rule about who may give it (D35). Asking changes
    nothing else.
  - Asking again while a request waits does nothing. It ends after a day, when
    it is answered, or when the device is removed. After a no, the device can
    ask again a day later; the switch works meanwhile. An answer to a request
    that ended is refused. A server doesn't ask.
  A device that takes the permission back while it is online ends the other
  device's screens. Its chats there are then shown as an offline device's:
  greyed out, with the last state it sent, or from the copy kept there, and
  an open chat goes to its copy. Its waiting approvals are no longer listed.
  Both come back with the permission.
  A subchat the user started on a device still reports back to its parent here,
  and its questions, proposals and messages reach it, also when that device may
  not use this one. That holds on the device the
  subchat was started from: if the parent moves to another one, that one has to
  allow the subchat's device for more reports to arrive.

## Capabilities and the mesh

- **Each device publishes its capability list**, with the OS-level permission
  state of each entry (granted / not granted / unsupported).
- **The Devices page** shows every device, its capabilities, online status,
  and the per-capability switch: always / ask / never for requests from other
  devices.
  - It also pairs: paste the link a device or `aitvarasd pair` shows, or
    show one from this Mac. Waiting devices are listed with their card.
  - A device this one can't reach itself stays listed with its name and
    "Syncs through" the server between them.
  - Each online device's own page: version and update, its agent CLIs
    and whether they're signed in, sign-ins in progress
    ([agents.md](agents.md), "Signing in from another device"), and its
    waiting approval cards.
  - The Mac keeps its device key in the Keychain, in one item per state
    directory that holds everything the app keeps there; isolated test
    profiles keep it in memory. After a self-signed update macOS asks for
    the login password before the new build may read it (see "Signing"
    under updates). The app checks without asking first; if macOS will ask,
    a dialog says why before the read (Continue or Later). A refused or
    cancelled read leaves other devices unreachable with Try Again (the
    dialog and Settings → Add device); the app never takes it for a missing
    key and never makes a new one, so paired devices keep knowing this Mac.
- **Each device's activity log stays on it.** Another device with a screen that may
  use it can read, search and explain it while both are online, in Activity; nothing of it
  is stored there. Long details are cut on the way, since a message between
  devices is at most 1 MiB. The log can't be changed or cleared from elsewhere.
- **Remote capability calls**
  - **Policy:** the owning device's policy applies. Approval cards appear on
    whichever device the user is at.
  - **Provenance:** every call is logged on both sides, with the calling chat
    and device.
  - **Unreachable device:** a call to an offline device fails fast with a
    clear "device offline" result: connecting gives up after 3 seconds, and
    for 1 second after that (longer each time it fails again, up to 10
    seconds), calls fail at once. It never hangs a turn.
- **Files** go to another device by themselves, see "Sending a file to a device".
- **Phones in the background.** Android keeps a lightweight connection while
  allowed. iOS (later) is woken by Apple push for a request and answers within
  its background window. Some capabilities, like file access, may need the app
  open, and the result says so.

## Sending a file to a device

Within D51. Any file, from any of the user's devices to any other one.

- **Who sends.** An agent, with the tool `aitvaras_send_file`: a path in its chat's
  folder, the device as `aitvaras_devices` names it, and a short note if it likes.
  Or the user, with **Send File…** on the page of the device that gets it, or **Send to
  Device…** on a file in a project's files. A server has no button; its agents send.
- **The tool** is offered in chats that work in a folder, subchats included, and not
  in the Aitvaras chat or to background jobs. Its card says "Send “Report.pdf”
  (2.1 MB) to “Phone”". The device is fixed when the card shows; two devices with the
  same name are refused with both codes, and the agent names the code. A yes is for this
  one file: the card offers nothing that lasts.
- **Which files.** A regular file inside the chat's folder, after following links, up
  to 400 MB. Folders, devices, files with a second hard link and everything agents may
  not read (keys, logins, browser data) are refused as in "Attachments". The file is
  copied once the call is allowed, from the same open file that was checked, and the
  copy is what is sent.
- **The way.** The sender stores the file and a row in its own database, then offers
  it: a random id, the name, size, SHA-256, the note, and which chat and agent sent
  it. The receiver answers only a device that belongs to the user's devices, checks
  its switch, the size and its free space, and fetches the file in pieces of 512 KB.
  Only what arrived whole and with the right hash is kept. It then answers, and the
  sender deletes its copy.
  - The same offer again, after a lost answer, is answered with "I have it" and
    stored once.
  - Broken off in the middle, nothing is left there, and the next try starts over.
  - A piece is served only to the device the file is for, and only while the file
    waits.
- **Away.** The tool answers at once: sent, or "waits until Phone is reachable".
  The sender tries again each time it reaches that device, a resting phone included:
  a file is something the phone tells the user about (D9). A phone with "Stay
  connected" off gets it when Aitvaras is opened.
- **When it can't arrive,** the row and the agent's answer say why: "“Receive files” is
  off on Phone", it hasn't enough space, too many files wait there, its version doesn't
  know this yet, or the sender's own copy changed or is gone. It isn't tried again by
  itself, except when that device was the one to update: then once each time it is
  reached. The user can try again or delete it.
- **Limits,** so neither an agent nor a hacked device can fill a disk:
  - 400 MB for one file, and one file at a time from each device.
  - 50 files of one device wait to be opened; more are refused until the user opened or
    deleted some. On a server, listing them with `aitvarasd files` counts as opening.
  - 50 files wait on the sender for one device; more are refused there, and the sender is told.
  - A nearly full disk: 1 GB stays free on both devices. What doesn't fit is refused
    before anything of it is copied or fetched, and what is there stays.
- **What the receiver keeps.** The file in `files/` in its state folder, readable by the
  user only and never by agents, until the user deletes it. The name is the sender's
  word: its last part only, without control characters and those that turn the reading
  direction, so "fdp.exe" can't look like "exe.pdf". On a Mac the file is marked as
  downloaded (quarantine), so macOS checks what the user opens from it.
- **Telling the user.** One notification for each file, "“Report.pdf” from Home server",
  with the sender's note below it, or else the chat's name. It never waits for another device that is in use (D41): the
  file is on this one. On a locked phone it says only "A file arrived".
- **Opening** is the user's click: Quick Look on the Mac, the app the user has for it on
  the phone. A server shows nothing: `aitvarasd files` lists what it got with the
  path, and `aitvarasd files --delete <id>` deletes one.
- **An app package on the phone,** whatever its name says and also one from a chat, goes
  to Android's installer. Aitvaras first says what
  it is: the app's name, its package name, the version and who sent it. Android then asks
  once more, says whether it replaces an installed one (only Android knows, without a
  permission to list every app), and refuses a package that is
  signed differently from the installed one. Each build of an own app must therefore be signed
  with the same key.
  - **The permission.** Android lets an app hand over packages only after the user
    allowed it in Android's settings ("Install unknown apps"). Aitvaras asks for it only
    when the user opens an app package and it is missing, never at the start and never because a
    file arrived. It is the same permission its own updates need. Android may close
    Aitvaras when the answer changes; the file is still there afterwards.
- **Unpaired:** files that wait for that device are deleted, and nothing more is taken
  from it, not even a file that was on its way. What came from it before stays.
- **The log.** On the sender `device.file.send` for the user's and the tool's own entry for
  an agent's, on the receiver `device.file.receive` with file name, size, the other
  device, chat and agent; a refused one too.

## Updates

Within D32. The server's is in `aitvarasd update`; what follows is the Mac's, and
"On a phone" says what differs there.

- **This Mac → Version** shows the running version and what the last
  check found: up to date, "Version X is available", or why it can't
  update (a build without the update key, an isolated test profile).
  **Check for Updates** asks the feed; **Update to X…** shows a card that
  names both versions, and only **Update** on that card installs. The app
  then quits and opens again.
- **Check for updates automatically** (on by default, This Mac → Updates)
  checks once a day and only shows what it found.
- **Keep this version** pins the Mac: it neither checks nor installs, and
  an update already approved is dropped, also one already downloaded.
- **Update on its own** (off by default, per device, the user's alone to
  switch): a Mac downloads and checks a new version in the background and
  installs it when the user quits; the page says "Version X installs when
  you quit". Turning it off, or **Keep this version**, throws a waiting
  version away. A server looks every six hours, waits until no chat works
  and no agent sign-in is open (an abandoned one counts only for its ten
  minutes), installs and restarts. A `.deb` or container install only shows its
  command. There is no card, because the switch is the OK; the policy reads
  the switch itself right before each install and the activity log names it.
- The update goes through the core's policy as `device.update`
  (`confirmable`, always asks) and is in the activity log.
- **What it accepts.** The feed (`aitvaras-mac-appcast.xml` on the latest
  GitHub release) and the archive must both carry a valid signature of the
  update key, the feed must name this app, and the version must be newer
  than the running one. Anything else installs nothing and says why: a
  tampered or re-signed archive or feed, a feed without a signature, an
  older or the same version, garbage. The feed's signature is always
  required, whatever earlier checks found. Sparkle does these checks
  (`SURequireSignedFeed`, `SUSignedFeedFailureExpirationInterval` 0, `SUVerifyUpdateBeforeExtraction`, key rotation
  and package installs off); the app refuses to update when any of these
  settings is missing.
- **Signing.** Every release is signed with one stable identity, so an
  update keeps the permissions macOS gave the app (they follow the
  signature's designated requirement). Keychain items only carry over with
  the Developer ID: macOS ties an item to the Apple team that made it, or,
  for an app without a team, to the exact build.
  - **Self-signed**, until there is a Developer ID: one self-signed
    certificate, and the requirement names it. The hardened runtime stays
    on; library validation is off, through one entitlements file, because
    a certificate without an Apple team can't pass it for the app's own
    Sparkle framework. Nothing else is turned off: no `DYLD_` variables, no
    debugger, no unsigned executable memory. It does mean macOS would load
    a library inside the app that isn't signed with the certificate, so
    anyone who can write to the installed app could add code to it; the
    release check catches a changed bundle before it ships, but macOS
    doesn't check the whole bundle at every launch. After each update macOS
    asks once for the login password before the new build may use the
    app's Keychain item; "Always Allow" lasts until the next update, while
    "Allow" covers that one launch, so macOS would ask each time the app
    opens. The Update card says this before the update (only for a build
    without an Apple team), and the app explains it again just before the
    read. The first download
    isn't notarized and must be allowed once in System Settings → Privacy
    & Security → Open Anyway.
  - **Developer ID**, once it exists: signed by the team, notarized and
    stapled, library validation on, and the requirement names Apple's
    anchor and the team. Keychain items carry over across
    updates. Switching changes the signing identity, so the update to the
    first Developer ID release asks for the Keychain item and permissions
    again, once.
  - Either way the release checks that the app and every piece in it
    (Sparkle's framework, its helper app and services, `aitvaras-mcp`,
    `aitvaras-dictate`) is
    signed with that one identity, the hardened runtime and a secure
    timestamp. Local builds use the Developer ID when it's in the Keychain,
    the self-signed certificate only when asked for, and ad-hoc otherwise.
  - A build signed with another certificate but a valid update signature
    would still install: the update key is the trust root, and it never
    leaves the release workflow and its offline backup.
- **On a phone** (This phone → Version) the button, the check and its switch, and
  **Keep this version** are the same. What differs:
  - After **Update** on the card the app downloads the package, checks it and
    hands it to Android, which asks once more, closes the app and replaces it.
    Nothing opens it again, so the card says so. For this reason there is no
    "Update on its own".
  - Android wants the user's OK, once, before an app may install apps. Aitvaras
    asks for it before it downloads anything, because Android may close the app
    when the answer changes.
  - It accepts a manifest (`aitvaras-android-update.json` on the latest release)
    with a valid signature of the update key, for the Android app, with a newer
    version and a build for this phone; then a package whose SHA-256 is the
    manifest's, with this app's package name and certificate, the version the
    user approved and a higher version code. The manifest of the server, which the
    same key signs, is refused. What fails is deleted, and the page and the
    activity log say why.
  - The core checks manifest and package (`aitvaras-updates`, the same code as
    the server's); the app checks what only Android can read from a package, and
    Android checks the certificate again.
  - A debug build has no update key and says "A debug build doesn't update itself."
- **Another version on another device.** A device on the same major
  version syncs and shows "update available". One on another major
  version syncs nothing; the Devices page says which side needs the
  update, and when it's this Mac, offers **Update This Mac…**.

## Sync

- **Replicated data** (memory, projects, settings, pairings, grants, service
  definitions) is an operation log.
  - Each operation has an id, a hybrid-logical-clock timestamp, the author
    device and a typed change.
  - Merge is deterministic, and a per-field last-writer-wins rule applies
    where two edits touch the same field.
  - Deletes are tombstones, compacted after every paired device has seen them.
- **Peers exchange missing operations** whenever they connect. The server, as
  an always-on peer, carries changes between devices that are never online
  together.
- **Clock is off.** When a received operation is more than one minute ahead
  of local time, the receiver saves it in a local quarantine and continues
  applying the rest of the batch. Quarantined operations affect neither
  registers nor the receiving clock, and the receiver does not relay them.
  The Devices status reports the authors with pending operations so the
  Devices page can mark them as "Clock is off".
  - The receiver retries on sync, on a Devices status refresh, and while its
    store is open, including offline. It clears an author's warning after
    applying the last pending operation.
  - Correcting a clock does not rewrite existing operation timestamps. If
    the sender already issued a future timestamp, its logical clock stays
    monotonic, and those operations become eligible as the receiving clock
    approaches their original timestamps.
- **Semantic contradictions** (two facts that disagree) go to the memory
  consolidator. It decides and notifies (D20). Users never see a sync conflict
  screen.

## Staying reachable

- **After a sleep or a change of network** a device looks for the others once,
  also when several such events come together, and ends connections that died
  meanwhile. The Mac listens for its wake-up and for a new network path, the
  phone for a new network and every 15 minutes while it stays connected. A
  server doesn't sleep; it notices a dead connection within a minute.
- **The Mac app isn't napped while it is needed** (#585): a chat or a command
  runs there, a chat waits for an answer, someone signs an agent in, or another
  device has one of its chats open. macOS slows down apps in the background,
  and the core with them. The app holds off only the nap, never the Mac's
  sleep, and only until the last of these ends. A device that vanished with a
  chat open counts for a minute. Lists that other devices keep up to date don't
  count, so an idle app naps as before.
  - Android has no such nap, but freezes or ends apps in the background. Its
    service ("Stay connected") prevents that while a device is paired; no chat
    runs on a phone.
  - The server is a system service, which Linux doesn't slow down.
- **A screen this version can't read** (from a newer version on the other
  device) is asked for three times, then only every ten minutes, when the app
  looks for its devices, when the other device runs another version, or when
  the user scrolls to another part. What notifies the user (the chats, the
  cards, the device's page), and a chat that shows but for some updates, is
  asked for every ten seconds instead, and every five minutes while the app
  rests. The user is told to update this device
  (`transcript-and-cards.md`, "While a chat loads").

## Chats across devices

- **The owner runs the chat.** Every other device subscribes to its view
  models remotely, with the same UI as a local chat. The user can also run a
  command suggested there ([chat.md](chat.md), "Running a suggested command").
- **Mirrors.** Read-only transcripts are kept per the project's mirror
  setting (default: all devices). An offline owner's chats stay readable
  everywhere.
  - A mirror is the chat's own append-only stream, pulled from the owner or
    any device that holds a copy, not part of the replicated operation log. A device pulls
    when a peer hints that its chats changed, when project settings change
    and every minute: first the heads (title, status, archive state,
    row count, owner),
    then only the rows it lacks, in pages. A head is applied only once all
    its rows are there, rows never go back to an older revision, and a head
    from before a Move never replaces one from after it. Protocol 1.6 signs
    archive state. An older head with unknown state is refreshed even at
    the same revision. A separate signature keeps
    the original head verifiable by older apps. The mark of a restricted
    chat ([local-models.md](local-models.md), "Restricted chats") is signed
    the same way. Agents get nothing of a copy without it, and a device that
    doesn't ask with `marks` gets no restricted chat.
  - Mirrors pass through any device: each one pulls from every device that
    talks to it and serves what it holds, so a phone reads a Mac's chats
    without ever meeting the Mac, through the server or, with no server or
    the server down, through another device that is awake (a Mac that
    listens, D9). Only paired devices are pulled from or served (an
    unpaired or revoked device's mirror requests are refused), and
    malformed heads and rows are refused.
  - **The owner signs.** Heads, rows and deletions carry the owner's
    signature and certificate (its device key, D9), and a device takes a
    copy only if they check, whoever relays it. A relay passes them on
    untouched (shortened outputs are shortened and signed by the owner),
    so it can hold a copy back or serve an old one, but never change one,
    plant one in another device's name or delete another device's chat.
    A Move adds a handover the old owner signs for the new one, sent to
    the new owner only with the answer that the Move committed; a copy from
    the new owner replaces the one held only along that chain of
    handovers, even while the old owner is offline. A deletion removes
    only copies its owner wrote at or after them on the same chain, never
    those of a later owner the chat was moved to. The owner must be one of
    the user's devices that wasn't removed, and every device that handed
    the chat on must have been one ("The list of devices"); a key this
    device never accepted counts for nothing. A paired device can still announce a chat
    under its own name (it always could); a copy already held is never
    replaced by one whose chain doesn't continue it.
  - Tool and command outputs over 16 KB keep their last 16 KB, marked as
    shortened; long tool inputs are cut too, and messages over 32 KB keep
    their beginning. Attachment references travel with the signed row.
    The first preview needs a direct connection to the paired owner.
    A verified cached copy can reopen while the owner is offline.
  - A device keeps copies only under a setting it knows: none for a
    project it hasn't synced yet, or under a value from a newer version.
  - With "all devices" (the default) every device keeps a copy, so a
    sleeping Mac's chats stay readable on the phone through the server or
    any other device that is awake. "Off" keeps no mirrors and the owner
    serves none; "selected" keeps them on the named devices only, and
    every holder serves them only to those. Copies pass on only through
    devices that keep them, so the device that should relay (usually the
    server) is named too; the app suggests it.
  - A mirror opens read-only, with the same transcript as a local chat, and
    names its owner. In place of the composer it says whose copy it is and
    whether that device is online, with Continue Here while it isn't (Open
    on it while it is, or Allow… while it is but doesn't allow this device,
    which opens that device's switch). The project's "Copies of Chats" menu sets the
    setting; under "Only on" it suggests naming a device that's always on,
    such as the server.
  - **Delete** is done by the owner (`chat.delete`, `confirmable`), once the
    user answered the dialog on whichever device they are (D46). A device that
    may use the owner sends that answer along; the owner checks it like any
    request and logs it. An app from before the dialog sends none, and the owner
    asks with a card, as it does for an agent. It deletes the chat and its transcript
    and leaves a tombstone, signed like a mirror head, that travels like
    one, so the mirrors disappear everywhere, the server's included, and an
    older head can't bring one back.
- **Move.** Both devices online, the chat idle. A chat moves at most 32
  times, as many handovers as its mirrors carry; after that a Move is
  refused with a reason. While a turn runs, the
  action reads "Move when this turn ends", and the Move then goes before
  the chat's queue: a message queued meanwhile doesn't start another turn
  here, it moves along and starts on the other device once the chat has
  arrived. Only a queue that was next does that, and only when the chat
  arrived whole. Any other queue arrives paused and waits for the user's
  own next turn: a paused chat's, the queue after a failed turn, one with
  a message still being edited (the edit doesn't move along), and one
  whose chat arrived without its branch checked out or was recovered.
  If that Move doesn't happen, the queue goes on after its notice. A waiting card must be answered
  first. That includes the handover card of a message held over budget
  (chat.md), also when its summary failed and the chat itself no longer
  works: the card would not arrive with the message. While that card's
  summary is being written the Move is refused too, and says so: the held
  message goes on by itself afterwards, and the chat can move then. It can be started from any device; the source's policy checks it
  (`chat.move`, `reversibleWrite`), the target's policy checks taking it
  (`chat.receive`), and both sides log it. Only paired devices can ask, and
  only a paired device can be the target.
  - **The agent prepares the handover** (a checkbox on the Move sheet, on
    by default; a request from another device carries it too). Before
    anything freezes, the source runs its policy check and asks the target,
    so a Move that would be refused costs no turn. Then the chat gets one
    turn with a note from Aitvaras, shown as a system row and built only
    from facts: where the chat goes, how its files travel (storage mode),
    and a request to leave the work so it can continue there (finish or
    pause, commit and push if that's how the project works, stop
    background processes) and to answer with a short handover. Nothing
    project-specific is built in: the agent knows how its project works.
    The turn runs in the chat's mode under the same policy as any other;
    a card it raises must be answered as usual. When the turn ends well,
    the Move below runs (the target is checked again, since the files may
    have changed; in a linked folder it waits up to two minutes, or the
    Move timeout if shorter, for the sync to deliver what the agent saved,
    and the chat says it's waiting). When it fails, can't start, or is
    stopped (even if the agent finished as the Stop arrived), the Move is
    called off and the chat says so; the user can still move it as it is
    by moving again without preparation. While a Move waits for a turn,
    another Move of the chat is refused. In a git project the WIP commit
    still carries whatever stayed uncommitted.
  - **Handover.** The source decides ownership while the devices are paired,
    including after a dropped connection or a restart:
    1. The source checks the target (folder, differences, a clone with
       changes of its own) before anything freezes.
    2. The source freezes the chat (it takes no messages and shows
       "Moving") and offers it: the transcript and the files, as parts the
       target fetches in chunks and checks against their SHA-256.
    3. The target stores the chat hidden, marks it ready, and tells the
       source with a digest of what it received.
    4. The source checks the digest, deletes its copy and commits; the
       target then shows the chat. A target that heard nothing asks the
       source for the outcome. If the source is permanently gone, unpair
       it on the target. The target recovers each fully received arrival
       as a new chat, preserving the transcript and finishing the checkout.
       This releases the project for later Moves. If the source still has
       the original, it retains its own chat ID.
    A failure, a refusal or the timeout (10 minutes) unfreezes the source,
    which stays the owner, and the target drops what it received. A restart
    of the source aborts its open offers; a restart of the target drops
    what it hadn't marked ready.
  - **Files** per storage mode ([projects.md](projects.md)). A project that
    lives on one device never moves its chats.
  - **Chat state** that is Aitvaras's own moves with it: the mode, the
    queue (a message being edited goes back to waiting) and the wake-ups.
    Grants for one chat will move too once they exist. A pending
    auto-continue stays behind: it belongs to the usage limit of the
    device that hit it.
  - **Agent session:** the target starts a fresh native session. Provider
    session files are never copied.
  - **Catch-up note.** The first turn on the target gets a short note,
    built only from facts, and the transcript shows it as a system row:
    where the chat came from and where it runs now, the folder and branch,
    what didn't move (ignored files, files that differed), and a summary of
    the conversation so far (at most 6 KB). Processes the chat had running
    aren't tracked yet, so the note doesn't list them.
  - **Every turn** starts with one fact line (never before a slash
    command, which must start its own message to run as one): the device the agent runs on
    (name, OS, architecture), its folder, and the other devices with
    whether they're online. The `aitvaras_devices` tool ([agents.md](agents.md))
    gives the details.
- **Continue from mirror.** Owner offline: the device asks the owner first
  and refuses if it answers (Move or steer it instead). When it can't
  reach the owner itself (they meet only through the server), it asks
  every device it talks to whether that one reaches the owner, and refuses
  if any does. A device only says hello to the owner for that and passes
  nothing on; one that wrongly says
  "offline" counts like one that can't be asked. That costs a second
  chat at most: Continue never touches the original. It creates a linked
  new chat on this device, seeded from the mirror. The original stays
  untouched, both chats link to each other (the links travel with Moves and
  mirrors), and nothing merges automatically. The policy checks it
  (`chat.continue`, `reversibleWrite`). A project that lives on one other
  device can't be continued here.
  - The headers link the two: "Continued from" on the new chat and
    "Continued as" on the original, each opening the other live or from
    its copy where this device can.
  - The new chat has the original's agent, title and mode, except that
    Full access becomes Auto: it is chosen on each device. Its first row
    and the catch-up note of its first turn say where it came from, which
    branch it is on and summarize the conversation (at most 6 KB).
  - In a git project the new chat gets its own branch,
    `aitvaras/chat-<id>`, checked out in this device's clone. It starts
    from the newest copy this device has of the original chat's branch (its
    worktree's, if it has one; the copy comes from an earlier Move or a
    push), otherwise from the default branch,
    and its first message says which. A clone with uncommitted changes, or
    one a chat of the project is running in or a Move is arriving into, is
    refused before anything is created; if the chat can't be created after
    all, the clone goes back to its branch.
- **Where chats run.** Each project's "New chats run on" setting (the
  device you start them on, or a named device) is replicated and
  preselects the composer's device picker, so long-running work starts on
  the server and never needs moving. Only this device or a paired one can
  be named. The core also knows "ask"; the Mac doesn't offer it yet.
  Nothing moves automatically when a Mac sleeps.
  - The picker offers the devices that have the project's folder (this Mac
    first). Which one is preselected: [projects.md](projects.md), "New chats
    run on". A project that lives on one device runs its chats only there.
  - The sidebar shows every device's chats under their project, marked
    with the device. In an open chat the device chip names where it runs;
    choosing another device opens the Move sheet.
