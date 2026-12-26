# Themes

Open [the gallery](../../images/themes.png) to see the same chat in all twelve built-in themes. Switch between the [interactive mockups](index.html) to compare the sidebar, chat, composer, effort control, Activity and Appearance settings. The app keeps its native layout, navigation and controls.

## Choose a theme

Open **View → Theme** or press ⇧⌘K and type a name such as `Night Shift`. In **Settings → Appearance**, each thumbnail shows the theme’s texture, type and buttons. Picking a theme changes all Helix windows.

To switch when macOS does, choose **System** and turn on **Match System with Separate Themes**. Pick a theme for each mode, such as Washi in daylight and Night Shift after dark. Each list includes only themes that support that mode. Choose **Light** or **Dark** to stay on one side of the pair. A direct choice from the grid, Quick Open or View turns off matching and saves the pair for later.

## Surfaces and type

What is the work written on? Each theme gives a different answer. Across all of them, color identifies the agent and shape shows its state.

| Theme | Modes | Type | Surface | Shape and line | Selection / hover | Composer and effort | Motion |
|---|---|---|---|---|---|---|---|
| Instrument (default) | light, dark | Inter or system | flat neutrals | 10–20 pt round, 1 pt hairline | tint / weaker tint | as today | as today |
| Gouache | light, dark | PT Serif, Iowan Old Style | cold-press grain, matte paint, two swatches at the canvas edges | torn painted edges, hard offset shadow, painted underline | solid ultramarine (dark: ochre) with a vermilion dab / sage wash | painted card, thick track, vermilion send | thick strand |
| Cyberpunk | dark | DIN Condensed caps, Menlo labels | static scanlines, cyan and magenta corner light | cut corners, neon pane edges, corner brackets | acid yellow / navy | hazard strip, cyan frame, bar-shaped knob | glowing strand |
| Blueprint | light, dark | DIN Alternate, Menlo | 24 pt drafting grid | square, dashed rails and strands, registration ticks | solid ink / blue wash | ticked frame, hairline track, diamond knob | thin dashed strand |
| Zine | light | Avenir Next, Superclarendon | newsprint with halftone corners | 2 pt ink outlines, pink offset shadow, dotted rail | navy / pink wash | outlined, pink shadow | chunky strand |
| Ledger | light, dark | Iowan Old Style, PT Mono | plain page | hairlines, no floating panes, the prompt set as a headline | stone tint / lighter stone | one-line track, block knob | strand turns three times slower |
| Night Shift | dark | Avenir Next, Palatino, Menlo | deep plum with a soft vignette | generous curves | dusk violet / plum | rose send | slow turn |
| Phosphor | dark | PT Sans, PT Mono caps and code | warm black glass with fine scanlines | narrow corners, amber brackets | amber / umber | glowing marks and amber send | lit strand |
| Washi | light, dark | Charter, Athelas, PT Mono | horizontal fibers on warm paper or black lacquer | fine double rule | ink or parchment / warm wash | vermilion seal | slow, fine strand |
| Notebook | light, dark | PT Sans, American Typewriter, PT Mono | cream or slate with 18 pt dots | small rounded corners | indigo / cool wash | teal send | regular turn |
| Botanical | light, dark | Avenir Next, Baskerville, PT Mono | eucalyptus vellum or deep green with fine grain | double rule | brass / leaf green | ochre send | slow turn |
| Bauhaus | light, dark | Helvetica Neue, Avenir Next caps, Menlo | chalk or carbon | square corners and 1.5 pt frames | yellow / gray | hard offset shadow and red bar | thick strand |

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

The themes refer to macOS font families by name. Helix ships [Inter under the OFL](../../../assets/macos/Fonts/README.md). Bauhaus uses Avenir Next for headings because Futura on the test Mac lacks Cyrillic glyphs.
