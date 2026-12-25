# Buttons and controls

Catalog: sections "Buttons" and "Corner radii".

## Buttons

Exactly four kinds, three sizes (`control.height.sm/md/lg`: 22, 28, 36 pt).
Labels are centered on their capitals.

| Kind | Look | Use |
|---|---|---|
| Primary | the two-stop Dusk gradient (`accent.primary`), white text | the one main action on a surface: Send, Approve, Start, Apply |
| Secondary | `fill.secondary` | the alternatives: Deny, Revise, Decline |
| Plain | no fill until hover | low-weight actions: Details, Forget, icon buttons |
| Destructive | red text, filled red only for the final confirmation | Delete |

States: normal, hover (`fill.hover`/darker gradient), pressed (slightly
darker), focus (2 pt `line.focus` ring, outset 2 pt; keyboard focus only),
disabled (`fill.secondary`, tertiary text).

- **One primary per surface.**
- **Icon-only buttons** are plain or secondary, square at their height, and
  always have a tooltip.
- **Send** is a 40 pt Dusk capsule; **Stop** a 40 pt secondary capsule.

## Chips and pills

Capsules at the control height. Neutral (`fill.secondary`) unless they carry a
state or risk: the access chip uses `risk.fill` / `risk.text` for full access.
Chips never shrink; rows fold instead. Only a long device or model name in the
composer's row is shortened first (see `composer.md`).

## Toggles and segmented controls

- **Switch:** 32 × 18 pt; on is the Dusk gradient.
- **Segmented control:** `fill.secondary` track, the selected segment raised on
  `surface.content` with `shadow.card`.

## Radii

`radius.sm` (8) for buttons, fields, rows and square chips; `radius.lg` (16) for
cards, code blocks, the composer, panels, popovers and windows; capsules for
chips, pills, Send and dots. Nested shapes are concentric (inner radius = outer
radius − padding). Inline code uses half of `radius.sm`. On phones the same
parts are rounder (`android.md`, "Different from the Mac on purpose").
