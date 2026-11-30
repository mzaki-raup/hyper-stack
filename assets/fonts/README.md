# Bundled fonts

These fonts are compiled into `HyperStack.exe` (`crates/hs-ui/src/fonts.rs`)
and offered in Settings → Appearance / Terminal / Editor next to the fonts
installed on the machine. Each one is redistributable under its own licence,
reproduced here verbatim as the licences require.

| Font | File | Licence | Role |
|---|---|---|---|
| JetBrainsMono Nerd Font Mono | `JetBrainsMonoNerdFontMono-Regular.ttf` | SIL OFL 1.1 (`JetBrainsMono-OFL.txt`) + Nerd Fonts patches, MIT (`NerdFonts-LICENSE.txt`) | Default terminal and editor font |
| Fira Code Nerd Font Mono | `FiraCodeNerdFontMono-Regular.ttf` | SIL OFL 1.1 (`FiraCode-OFL.txt`) + Nerd Fonts patches, MIT | Optional |
| BitstromWera Nerd Font Mono (Bitstream Vera Sans Mono) | `BitstromWeraNerdFontMono-Regular.ttf` | Bitstream Vera licence (`BitstreamVera-LICENSE.txt`, permissive, redistributable) + Nerd Fonts patches, MIT | Optional |
| Noto Color Emoji | `NotoColorEmoji.ttf` | SIL OFL 1.1 (`NotoColorEmoji-OFL.txt`) | Colour emoji, the default style (FEAT-0147, ADR-037) |
| Twemoji (Mozilla's COLR build) | `TwemojiMozilla.ttf` | Graphics CC-BY 4.0, font build Apache-2.0 (`Twemoji-LICENSE.md`) | Colour emoji, the other style |

Not bundled: **Anthropic Sans** (proprietary brand font, not licensed for
redistribution). Like any other font installed on the machine it appears in
the system-font list and can be selected, but the app never ships it.

Source: the `patched-fonts/` tree of <https://github.com/ryanoasis/nerd-fonts>
(regular weight, "Mono" variant with the Nerd Font glyphs squeezed to one
cell). The OFL forbids selling the fonts on their own and requires derived
fonts to drop the reserved names; both are satisfied by embedding unchanged
files. Interface text uses egui's default fonts unless a system font is
chosen.

## The emoji fonts

Both are embedded unchanged and are never offered as a text font: the app
reads their pictures and paints them over the emoji in every text
(`crates/hs-ui/src/emoji/`). Settings → Appearance → Emoji picks one, or
the single-colour outlines.

| File | Bytes | SHA-256 | Source |
|---|---|---|---|
| `NotoColorEmoji.ttf` | 10,730,124 | `15671215ab769fdc7162a045d56fd7d7e477c51b04e6b3c761d914d8fdd6cc44` | <https://github.com/googlefonts/noto-emoji>, tag `v2026-09-24-unicode18_0`, `2D/fonts/NotoColorEmoji.ttf` (bitmap strikes, CBDT) |
| `TwemojiMozilla.ttf` | 1,474,284 | `6d90152ee0d29e82fe2a87793af5aa4b7ad13e6538360889e141e81ed299ee8e` | <https://github.com/mozilla/twemoji-colr>, release `v0.7.0`, `Twemoji.Mozilla.ttf` (colour layers, COLR version 0) |

Twemoji's graphics are © Twitter, Inc and other contributors, licensed
CC-BY 4.0 (<https://creativecommons.org/licenses/by/4.0/>); the
attribution is shown in Settings → About and in the README, as the
licence asks. Noto Color Emoji is © Google LLC under the SIL Open Font
License 1.1.
