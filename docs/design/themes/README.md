# Themes

Open [index.html](index.html) to switch between the mockups. It shows the window with the sidebar, chat, shelf, composer, effort control, Activity and Appearance settings. It is a sketch of the character of each theme: the app keeps its own layout, navigation and controls.

A theme answers one question differently: what is this work written on? The strand, its state shapes and the five agent hues stay, so color still says who is working and shape still says the state.

| Theme | Modes | Type | Surface | Shape and line | Selection / hover | Composer and effort | Motion |
|---|---|---|---|---|---|---|---|
| Instrument (default) | light, dark | Inter or system | flat neutrals | 10–20 pt round, 1 pt hairline | tint / weaker tint | as today | as today |
| Gouache | light, dark | PT Serif, Iowan Old Style | cold-press grain, matte paint, two swatches at the canvas edges | torn painted edges, hard offset shadow, painted underline | solid ultramarine (dark: ochre) with a vermilion dab / sage wash | painted card, thick track, vermilion send | thick strand |
| Cyberpunk | dark | DIN Condensed caps, Menlo labels | static scanlines, cyan and magenta corner light | cut corners, neon pane edges, corner brackets | acid yellow / navy | hazard strip, cyan frame, bar-shaped knob | glowing strand |
| Blueprint | light, dark | DIN Alternate, Menlo | 24 pt drafting grid | square, dashed rails and strands, registration ticks | solid ink / blue wash | ticked frame, hairline track, diamond knob | thin dashed strand |
| Zine | light | Avenir Next, Superclarendon | newsprint with halftone corners | 2 pt ink outlines, pink offset shadow, dotted rail | navy / pink wash | outlined, pink shadow | chunky strand |
| Ledger | light, dark | Iowan Old Style, PT Mono | plain page | hairlines, no floating panes, the prompt set as a headline | stone tint / lighter stone | one-line track, block knob | strand turns three times slower |

## How it maps to SwiftUI

- One `HelixStyle` value per theme: colors per mode, fonts, radii, stroke widths, strand stroke and dash, surface shape (round, painted, cut, square), texture and shadow. `instrument` holds today's numbers. Views read tokens and never test a theme by name.
- The renderer caches a deterministic 2× tile for each texture and mode. It supports grain, halftone, grid, scanlines, an 18 pt dot grid, paper fibers and fine grain. The Appearance thumbnails reuse the tiles, title effects, frame marks and composer shadows.
- Each `HelixSwatch` can supply a `HelixSyntaxPalette` for the code well. Without one, strings, literals, keywords, names and removed lines take the moss, amber, iris, azure and error colors. Changes and the document viewer use the same code colors and monospaced face.
- Quick Entry follows the main composer's type, shape, marks and offset shadow. The shadow belongs to the backing shape so native text stays on its own layer. Fixed-layout Office pages keep their original font metrics.
- Glow and offset shadows are static layer shadows. The strand keeps its Core Animation loop and stops with Reduce Motion.
- Increase Contrast and Reduce Transparency turn off textures and canvas effects, including the edge vignette. Increase Contrast also strengthens lines and removes title echoes.
- A theme with one mode sets the window appearance itself. The picker says `dark only` or `light only` and keeps the stored System, Light or Dark choice for the other themes.
- Chat font keeps two choices. The first is the theme's face, or Inter where a theme names none. System overrides it.

The code is in `macos/UI`. `Theme.swift` defines values, `Surfaces.swift` draws shapes, textures, titles and frame marks, and `Appearance.swift` stores the choice. `Tests/check-theme.sh` checks contrast, agent color separation, persistence and the full Russian alphabet in each named font family. It checks the font's own glyphs so system fallback cannot hide a missing letter.

## Where the app differs from the mockup

- The effort picker keeps its own dark sky for Persistent in every theme. Its double helix takes the theme's colors (`HelixStyle.twist`), stroke and print offset, and the knob is a round bead everywhere: the square and cut knobs of the mockup looked crude.
- The sidebar and the right panel sit flush with the chat behind one line, so cut or painted pane edges and the pane shadow are not drawn. Rows, buttons and the composer keep the theme's shape.
- Ledger does not set the prompt as a headline.
- The dotted and dashed sidebar rails are not built.
- Generated artifacts and the Daily Card keep their own designs.

## Contrast

`check-theme.sh` checks all built-in themes, including Instrument, in each supported mode with and without Increase Contrast. The 4.5:1 minimum covers 11 foreground colors on the canvas, sidebar, composer and code well, five syntax colors on the well, message bubbles, selected rows and their icons, and the send button. In Workspace, selected Markdown uses the theme’s main text color so links stay legible against the selection.

## Sources and licenses

Nothing below is copied into the repository. The mockup's textures are generated in the file.

| Source | Used for | License |
|---|---|---|
| [Ghostty themes](https://ghostty.org/docs/features/theme) | a theme is plain data, with separate light and dark | docs only |
| [Warp custom themes](https://docs.warp.dev/terminal/appearance/custom-themes/) | accent, background and texture as fields of one file | docs only |
| [VS Code color themes](https://code.visualstudio.com/api/extension-guides/color-theme) | a theme declares whether it is light or dark | docs only |
| [Obsidian CSS variables](https://docs.obsidian.md/Reference/CSS+variables/About+styling) | views read named variables only | docs only |
| [Raycast Theme Studio](https://manual.raycast.com/themes) | small palette, live preview | docs only |
| [Inferno](https://github.com/twostraws/Inferno) | reference for SwiftUI shaders | MIT |
| [Paper Shaders](https://github.com/paper-design/shaders) | reference for paper grain | Apache 2.0 since 0.0.77 |
| [Gouache guide](https://www.jacksonsart.com/en-us/a-guide-to-gouache), [gouache and watercolor](https://www.dickblick.com/learning-resources/how-to/gouache-vs-watercolor/) | opaque, matte, flat pigment | reference only |
| [NEONFRAME build notes](https://abbod.de/projects/neonframe), [Cyberpunk UI](https://uilingo.dev/styles/cyberpunk-ui/) | two color channels, cut corners, glow without filters, lift dim text | reference only |

Fonts are the ones macOS ships (PT Serif, Iowan Old Style, DIN, Menlo, Avenir Next, Superclarendon, PT Mono), named at run time and never redistributed. All except Avenir Next Condensed, which is unused, have Cyrillic on this Mac. Inter is already bundled under the [OFL](../../../assets/macos/Fonts/README.md). No brand names, characters or logos from games or films.
