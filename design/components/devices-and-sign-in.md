# Devices, pairing and signing in

Catalog: sections "Settings" (the device pages) and "Signing in an
agent". Behavior: `docs/features/devices-and-sync.md`.

Devices live in Settings, one page each; the old Devices page in the main
window goes away.

## A device's page

Groups, top to bottom, each only where it applies:

1. **Version:** an update and its button, "Update on its own".
2. **Agents:** each CLI with its version, and Sign In… when signed out.
   Then **Pi**, which comes with Aitvaras and needs no sign-in: its version and
   "Comes with Aitvaras, for local models.", or that it is missing from Aitvaras
   on that device. On This Mac its row has Licenses…, a sheet with the license of
   Pi and of everything compiled into it. The phone shows no licenses, because
   it carries no Pi; a server keeps them in a file next to its own.
3. **Notifications.**
4. **Other devices:** whether they may use this one, and where it is reachable.
5. **Activity:** how long entries are kept, Clear….
6. **Unpair…** (destructive, asks first); not on this Mac.

Offline: a bar says since when, and its settings are greyed.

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
A waiting device counts in the Dock badge only where the user can say yes.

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

**No history.** The row shows the sign-in in progress or why the last one
failed. One that was cancelled or worked leaves nothing behind.
