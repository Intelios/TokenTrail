# TokenTrail 2 — identity

## Brief

**Summary** — TokenTrail is a private, local desktop dashboard that reads the usage
logs your AI coding tools leave behind and keeps the whole trail: tokens, estimated
cost, models, projects and trends, on your machine.

**Audience** — Developers and heavy AI-coding users on macOS and Windows. They meet
the mark first as a dock/app icon and favicon, then in the app header, README and
release builds.

**Brand adjectives** — quiet, luminous, precise, continuous, candid.

**Avoid feeling** — loud, playful, corporate, cluttered.

**Promise / big idea** — Every token leaves a trace. TokenTrail keeps the whole trail
and turns it into one clear picture.

**Competitive landscape** — Developer and analytics tools default to blue, upward
charts, arrows, sparkles, gradient blobs, hexagons and terminal prompts. TokenTrail 1
used the Marathon Bone icon: an orange block T over a four-colour token-mix band.
TokenTrail 2's *void* interface is OLED black, lowercase Geist, soft glow, thin
coloured traces and dots. The open territory is a warm token with a luminous trail
in the dark — a mark that looks like a real dock icon rather than a dashboard glyph.

**Constraints** — Keep TT1 orange and the Marathon Bone block T out. The name stays
lowercase (`tokentrail`) with no version number in the mark. Wordmark is Geist
Medium (SIL OFL, bundled in `crates/app/assets/fonts/`), converted to outlines.

**Assumptions made** — The product name in the mark stays `tokentrail`; the primary
lockup is horizontal; the dock icon is the first test.

## Round 2 — icon-first concepts (current)

Overview: `round2/overview.png`. Colour leads this round because the dock icon is the
brief; every concept also has a flat one-colour symbol and horizontal lockup.

| | Direction | One-line idea | Why it works in the dock |
| --- | --- | --- | --- |
| A | **Wake** ← recommended | A warm token at the head of one cool, tapering wake — every token leaves a trace. | The most minimal and scalable: a clear, luminous silhouette at 32 px that still reads as a comet in one colour. |
| B | **Ribbon** | Three coloured trails — your tools and models — flow into one warm token. | Closest to the product's multi-harness story and the most colourful in a crowded dock; busier at 32 px than Wake. |
| C | **Whorl** | One continuous trail curls around the token: kept history, nothing lost. | The most radial and jewel-like; a continuous ribbon reads as a record that keeps winding. |

### Files — `round2/`

- `wake-icon.svg`, `ribbon-icon.svg`, `whorl-icon.svg` — 512 × 512 coloured app-icon
  working masters (rounded tile, gradients, glow).
- `wake-symbol.svg`, `ribbon-symbol.svg`, `whorl-symbol.svg` — flat one-colour symbols
  (256 × 256).
- `wake-lockup.svg`, `ribbon-lockup.svg`, `whorl-lockup.svg` — flat symbol + outlined
  `tokentrail` wordmark.
- `overview.html` / `overview.png` — the round-two board (cards + 64 px dock tests).

The concept icon masters use sampled ribbon curves and gradients/glow filters to
judge the dock look; the flat symbols and lockups are the printable fallbacks. The
chosen direction's final kit will rebuild the ribbons as clean few-anchor Béziers,
expand strokes, and supply colour, one-colour, reversed, small-size and icon assets.

## Round 1 — retired (archive)

`round1/concepts/` holds the first round: **Confluence** (three trails into one
token), **Trail T** (capital T with trailing tokens) and **Lowercase Trail**
(lowercase t + wordmark). Trail T and Lowercase Trail were rejected outright;
Confluence was judged mediocre and not appealing enough as a dock icon. All three
are superseded by round 2.

The full logo kit is not built yet — it follows once a round-two direction is picked.
