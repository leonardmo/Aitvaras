# Motion

Motion is specified once, here, and implemented per platform from the same data.
Nothing about an animation is decided in platform code: if an app needs a timing
that isn't in the tokens or in `choreography.json`, it's added here first.

## Two layers

1. **Primitives** (tokens in `../tokens/motion.tokens.json`, generated into CSS
   and Swift like every other token):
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
| `quick` | 0.35 s / 0.86 | 0.5 s | small things appearing |
| `pop` | 0.45 s / 0.62 | 0.74 s | a tool icon landing, with a little bounce |
| `smooth` | 0.6 s / 1.0 | 0.89 s | layout you follow with your eyes: composer resize, history opening |
| `calm` | 1.1 s / 1.0 | 1.62 s | big elements entering or leaving: the live view opening, closing, moving into the tool bar |

The activity panel is slow on purpose: the user should be able to follow what
moves where.

## Track properties

| Property | Meaning | SwiftUI | Compose | Web |
|---|---|---|---|---|
| `opacity` | fade | `.opacity` | `alpha` | `opacity` |
| `height`, `width` | size, `"auto"` = natural size | layout change in `withAnimation` | `animateContentSize` | measured height, WAAPI |
| `offsetY` | small vertical travel, in pt | `.offset(y:)` | `offset` | `transform: translateY` |
| `scale` | only while moving; never at rest (no scaled icons) | `.scaleEffect` | `scale` | `transform: scale` |
| `frame` | the element travels to another element's frame | `matchedGeometryEffect` | `SharedTransitionLayout` | measured rects (FLIP) |
| `cornerRadius` | `"full"` = capsule or circle | `.clipShape` animatable radius | `RoundedCornerShape` | `border-radius` |
| `fill`, `highlight` | color changes | color animation | `animateColorAsState` | color transition |

A `delay` is either milliseconds or a spring name, meaning "after that spring
settles".

## Reduce Motion

With Reduce Motion on, tracks that move (size, position, scale, frame) complete
instantly; opacity and color still animate. The setting "Play animations even
with Reduce Motion" turns everything back on. Loops (the running dot, needs-you
rows, the working pill) stop on their first frame unless that setting is on.

## At rest, on the pixel grid

While something moves, sizes pass through fractions of a pixel. At rest every
element sits on whole device pixels: SwiftUI and Compose snap layout; the web
rounds line heights and spacing. The catalog checks this after each animation
settles (`checkCentering` in `catalog/catalog.js`).
