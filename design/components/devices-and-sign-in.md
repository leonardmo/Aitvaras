# Devices, pairing and signing in

Catalog: sections "Settings window" (the device pages) and "Signing in on
another device". Behavior: `docs/features/devices-and-sync.md`.

Devices live in Settings, one page each; the old Devices page in the main
window goes away.

## A device's page

Groups, top to bottom, each only where it applies:

1. **Version:** an update and its button, "Update on its own".
2. **Agents:** each CLI with its version, and Sign In… when signed out.
3. **Notifications.**
4. **Other devices:** whether they may use this one, and where it is reachable.
5. **Activity:** how long entries are kept, Clear….
6. **Unpair…** (destructive, asks first); not on this Mac.

Offline: a bar says since when, and its settings are greyed.

## Add device

Two groups: paste another device's pairing link, or show one from this Mac as a
code to scan and a link to copy. A link works once, for 10 minutes, and the time
left counts down in tabular digits.

## Signing in an agent on another device

Opens in the agent's own row on the device's page:

1. An approval card names the agent and the device.
2. **The site is named before the browser opens**, with when it expires. Below
   it, 16 pt apart: a code to type there, large and mono in a well with Copy at
   its right end; or a field for a code to bring back. The foot is a card's:
   Use a Code Instead alone on the left, Cancel and Open in Browser (or
   Continue) on the right.
3. A bar says how it ended: signed in, expired (Try Again), or the browser
   couldn't reach this Mac (Use a Code Instead).
