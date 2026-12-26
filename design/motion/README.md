# Motion

Motion is specified once, here, and implemented per platform from the same data.
Nothing about an animation is decided in platform code: if an app needs a timing
that isn't in the tokens or in `choreography.json`, it's added here first.

## Two layers

1. **Primitives** (tokens in `../tokens/motion.tokens.json`, generated into CSS,
   Swift and Kotlin like every other token):
   - `spring.*` for everything that moves or changes size: `{ response,
     dampingFraction }`.
   - `duration.*` + `easing.*` for color and opacity only.
2. **Choreography** (`choreography.json`): each named animation is a list of
   tracks. A track says which element (`target`), which property, from and to
   which value, which primitive drives it, and an optional delay. The order of
   tracks plus their delays is the whole sequence.

`node scripts/build.mjs --check` fails if a choreography names a spring,
duration or easing that doesn't exist. The catalog plays `choreography.json`
directly (`catalog/motion.js`), so what you see there is the spec.

`make tokens` also writes it as Swift and Kotlin
(`../generated/swift/AitvarasMotion.swift`,
`../generated/kotlin/app/aitvaras/tokens/AitvarasMotion.kt`), one constant per
track: `composer.resize` becomes `AitvarasMotion.Composer.Resize`. An app
animates with a track's `animation` (SwiftUI) or `spec()` (Compose); both
already wait for the track's delay.

## Two classes of motion

Every animation belongs to one of two classes; each entry in
`choreography.json` says which, and the build enforces the limits.

| Class | When | Allowed | Feel |
|---|---|---|---|
| **Interface** | the user did something and waits for the result: collapse, expand, open a panel, resize the composer, switch history, menus, sheets | `spring.snappy` (most of the way in about 0.2 s, settled by 0.45 s), `duration.fast` (120 ms), `duration.standard` (200 ms) | fast and snappy, still smooth; never makes the user wait |
| **Agent** | the user watches the agent work: live views, tool bubbles, narration, thinking, progress, the working pill's loop | every spring and duration, up to `spring.calm` (1.6 s) | slow enough to follow, satisfying, since the user is waiting anyway |

Rules of thumb: if a click started it, it's interface motion. Loops (the
running dot, needs-you rows) are neither; they follow the Reduce Motion rules.

## Why springs

A spring is the one primitive all three platforms share natively, with the same
two parameters, so no curve is re-tuned per platform:

| Platform | Implementation |
|---|---|
| SwiftUI | `.spring(response:dampingFraction:)` (generated as `AitvarasTokens.Spring.*`) |
| Compose | `spring(dampingRatio = dampingFraction, stiffness = (2π / response)²)` |
| Web | `linear()` easing sampled from the same curve, run for the spring's settle time (generated as `--spring-*` and `--spring-*-duration`) |

`scripts/spring.mjs` holds the math (curve, settle time, CSS sampling), shared by
the generator and the catalog.

| Spring | response / damping | Settles | Use |
|---|---|---|---|
| `snappy` | 0.3 s / 1.0 | 0.45 s | interface motion: everything the user triggers |
| `quick` | 0.35 s / 0.86 | 0.5 s | small things appearing |
| `pop` | 0.45 s / 0.62 | 0.74 s | a tool icon landing, with a little bounce |
| `smooth` | 0.6 s / 1.0 | 0.89 s | agent layout you follow with your eyes: narration, progress, the summary below the panel |
| `glide` | 0.5 s / 1.0 | 0.74 s | a live view shrinking into its tool bubble, one continuous move |
| `calm` | 1.1 s / 1.0 | 1.62 s | big elements entering: the live view opening |

The agent's motion is slow on purpose: the user should be able to follow what
moves where. The interface's motion is quick on purpose: it answers a click.

## Track properties

| Property | Meaning | SwiftUI | Compose | Web |
|---|---|---|---|---|
| `opacity` | fade | `.opacity` | `alpha` | `opacity` |
| `height`, `width` | size, `"auto"` = natural size | layout change in `withAnimation` | `animateContentSize` | measured height, WAAPI |
| `offsetY` | small vertical travel, in pt | `.offset(y:)` | `offset` | `transform: translateY` |
| `scale` | only while moving; never at rest (no scaled icons) | `.scaleEffect` | `scale` | `transform: scale` |
| `frame` | the element's outline travels and resizes to another element's frame; never by scaling, so rounded shapes don't distort | `matchedGeometryEffect` (frame) | `SharedTransitionLayout` / `animateBounds` | an animated `clip-path: inset(… round r)` over the area spanning both frames |
| `size` | width and height of one shape together, from one spring, so its corner moves in a straight diagonal | frame change in one `withAnimation` | `animateContentSize` / `animateDpAsState` on both | one animation of `width` + `height` |
| `shadow` | the shape's shadow shrinks and fades with it; never pops | `.shadow` with animated radius and opacity | `shadow` elevation animation | `box-shadow` interpolation |
| `cornerRadius` | `"full"` = capsule or circle | `.clipShape` animatable radius | `RoundedCornerShape` | `border-radius` |
| `fill`, `highlight` | color changes | color animation | `animateColorAsState` | color transition |

A `delay` is milliseconds, a spring name ("after that spring settles"), or a
fraction of a spring ("0.7 × glide", 70% into it). An optional `note` explains a
track in words.

## Frame rate

Every animation runs at the display's full refresh rate (120 Hz on ProMotion),
also while text streams in. That holds only if the main thread isn't on the
critical path, so:

- **Move with transform and opacity only** (translate, scale, alpha). Those run
  on the compositor (Core Animation's render server, Android's RenderThread, the
  browser's compositor) and keep their pace when layout or text is busy.
- **Don't animate layout while content streams.** A region whose content grows
  (terminal output, narration, a reply) gets a fixed size, and new content slides
  in by transform. The activity panel keeps one size per run for this reason.
- **Keep the transcript still.** An element that animates a lot inside the
  transcript (the activity panel) has a fixed size for as long as it animates,
  so the long text of a chat around it is never re-laid out by it.
- **One movement, one animation.** When a shape changes width and height, both
  come from the same animation on the same thread, so they can't drift apart
  into two movements. Don't split one visual change across a clip on the
  compositor and a layout change on the main thread.
- **Shapes change outline, not scale.** Scaling a rounded rectangle unevenly
  turns it into an oval. A shape that changes size and corner radius (a live
  view shrinking into a bubble) animates its outline instead; keep that surface
  plain (no text left on it) so each frame is a cheap repaint.
- In SwiftUI, animated views avoid layout-dependent modifiers on large text and
  use `geometryGroup()` / `drawingGroup()` where it helps; on Android,
  `graphicsLayer` transforms instead of size or offset modifiers.

The catalog follows the same rules; the only animation in the activity panel
that isn't a transform or opacity is the shrinking outline, a clip on a plain
surface.

## Reduce Motion

With Reduce Motion on, tracks that move (size, position, scale, frame) complete
instantly; opacity and color still animate. The setting "Play animations even
with Reduce Motion" turns everything back on. On Android the system's setting
takes out every animation, fades too, and the setting is called "Always play
animations". Loops (the running dot, needs-you rows, the working pill) stop on
their first frame unless that setting is on.

## At rest, on the pixel grid

While something moves, sizes pass through fractions of a pixel. At rest every
element sits on whole device pixels: SwiftUI and Compose snap layout; the web
rounds line heights and spacing. The catalog checks this after each animation
settles (`checkCentering` in `catalog/catalog.js`).
