# Themes

Open [the gallery](../../images/themes.png) to see the same chat in all twelve built-in themes. Switch between the [interactive mockups](index.html) to compare the sidebar, chat, composer, effort control, Activity and Appearance settings. The app keeps its native layout, navigation and controls.

## Choose a theme

Open **View → Theme** or press ⇧⌘K and type a name such as `Night Shift`. In **Settings → Appearance**, each thumbnail shows the theme’s texture, type and buttons. Picking a theme changes all Helix windows.

To switch when macOS does, choose **System** and turn on **Match System with Separate Themes**. Pick a theme for each mode, such as Washi in daylight and Night Shift after dark. Each list includes only themes that support that mode. Choose **Light** or **Dark** to stay on one side of the pair. A direct choice from the grid, Quick Open or View turns off matching and saves the pair for later.

## Accent color

In **Settings → Appearance**, **Theme Default** keeps the colors that come with each theme. Choose **System** to follow the Mac accent, or select Blue, Purple, Pink, Red, Orange, Yellow, Green or Teal. For another color, select **Custom**, use the color well or enter a `#RRGGBB` value, then click **Apply**.

Helix adapts the shade for readability in each mode and with Increase Contrast. Your saved color stays the same. The accent applies to Astra, links, switches, focus highlights and the first strand of the effort control. Code, errors, warnings and subagent colors keep their own palettes.

Turn on **Tint Send button with accent** to use the accent for Send in the composer and Quick Entry. Helix chooses a contrasting arrow. With **Theme Default**, this uses the theme’s Astra color. Leave the switch off to keep the original Send colors. Your accent applies across themes. The editor, gallery and exported files keep each theme’s original colors.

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

The code is in `macos/UI`. `Theme.swift` defines the style and color types. `BuiltInThemes.swift` holds the presets and `ThemeFile.swift` reads and writes theme files. `Surfaces.swift` draws shapes, textures, titles and frame marks. `Appearance.swift` stores the choice. `Tests/check-theme.sh` checks contrast, agent color separation, persistence and the full Russian alphabet in each named font family. It checks the font's own glyphs so system fallback cannot hide a missing letter.

## Where the app differs from the mockup

- The effort picker keeps its own dark sky for Persistent in every theme. Its double helix takes the theme's colors (`HelixStyle.twist`), stroke and print offset, and the knob is a round bead everywhere: the square and cut knobs of the mockup looked crude.
- The sidebar and the right panel sit flush with the chat behind one line, so cut or painted pane edges and the pane shadow are not drawn. Rows, buttons and the composer keep the theme's shape.
- Ledger does not set the prompt as a headline.
- The dotted and dashed sidebar rails are not built.
- Generated artifacts and the Daily Card keep their own designs.

## Contrast

`check-theme.sh` checks the 12 presets in all 40 supported combinations of light, dark and Increase Contrast. Each role keeps its sRGB values alongside the dynamic color. Theme copies, the Workspace viewer and the checks can request an exact variant regardless of the current display settings.

- The [4.5:1 text minimum](https://www.w3.org/WAI/WCAG22/Understanding/contrast-minimum.html) covers text and status colors on the canvas, sidebar, composer, popovers and code well. The check composites hover, press, selection, message, question and image-reference backgrounds before measuring. It also checks inline code, chat fences, line numbers, highlighted changes and search matches.
- The [3:1 minimum for non-text contrast](https://www.w3.org/WAI/WCAG22/Understanding/non-text-contrast.html) covers control boundaries, marks, focus and usage bars. The frame and field border separate interactive areas. A short mark identifies the selected row when using the keyboard. The lighter line is for decoration. Inline code uses the tint for its background so stronger lines never become code fills.

These are palette checks. They do not measure the effect of display profiles, textures or antialiasing on individual pixels.

## Custom themes

In **Settings → Appearance**, choose **New Custom Theme…**. Name your theme, choose a base and select the modes it supports.

- Use **Light** and **Dark** to edit the two palettes independently. The preview updates as you adjust the surfaces, text, Astra, message bubbles, Send button and code colors. The WCAG indicator shows the lowest contrast ratio for the previewed mode, including Increase Contrast. Aim for at least 4.5:1. You can still save a lower-contrast theme.
- Choose **Style** to change corners, the radius multiplier, texture, frame mark and fonts for chat, headings and code. Returning to a base theme restores its edits while the sheet stays open.
- Click **Save and Use** to add the theme to `~/.helix/themes/` and select it. Helix generates an ID from the name and adds a number if needed. To revise a custom theme, select it and choose **Edit…**. **Save** keeps the ID and filename even if you change the display name. If the file changed elsewhere, copy your draft before reopening it.

### Share a theme

**Copy Theme JSON** copies the selected theme or the draft in the editor. To try a theme someone sent you, copy the JSON object without Markdown fences and click **Paste Theme JSON** in Appearance. Helix checks it, saves it as a new file and selects it. If the ID or filename is taken, Helix makes a separate copy. An invalid paste leaves the files and your selection alone. Creating or pasting a theme turns off system matching and remembers the pair.

The **…** menu offers **Export…**, **Import Theme…**, **Duplicate as Custom Theme…** and **Open Themes Folder**. Importing and duplicating leave your selection alone. For a selected custom theme, **Open JSON** opens its file in your default app and **Delete…** asks before moving it to the Trash. Saving external edits updates Helix automatically.

### Ask Astra

Ask the lead in an interactive chat to “make a theme called Tide with a teal accent and use it now.” You can also ask for a change to a saved theme without switching away from the one you’re using. For a separate version, ask for a new ID. Reusing an ID through `config` replaces the contents of that custom file.

The [config tool](../../../src/tools/help.rs) reads the current settings with `{}` and an individual theme with `{"op":"get","custom_theme":"tide"}`. To save a theme, use `"op":"set"` and supply the complete theme object as `custom_theme`, including its `id`. To select it in the same request, include that ID as `theme`. Built-in IDs are reserved.

### JSON fields

Each `.json` file describes one theme. You can start with just a few fields. For example, save the following as `tide.json`.

```json
{
  "id": "tide",
  "name": "Tide",
  "textFace": "Avenir Next",
  "monoFace": "Menlo",
  "texture": "dots",
  "mark": "doubleRule",
  "radius": 0.6,
  "light": { "canvas": "#F6FBFC", "mint": "#005C6A" },
  "dark": { "canvas": "#0D1C24", "mint": "#67DFD4", "syntax": { "string": "#ADE79E" } }
}
```

Use a unique `id` so your theme remains selected after a rename. If omitted, the ID comes from the filename. Built-in IDs are reserved. If two files share an ID, Helix leaves both out of the gallery until you give them distinct IDs. A selected theme with a conflicting ID falls back to Instrument. A theme with just a `dark` or `light` palette uses that mode only. Set `modes` to `both` to support both modes even if you only customize one. Custom themes appear in **View → Theme**, Quick Open and the corresponding light or dark choices for system matching.

- Each palette takes `#RRGGBB` values. The sidebar uses `side`, the composer uses `surface` and Astra uses `mint`. Missing colors come from Instrument. The `syntax` object accepts `string`, `literal`, `keyword`, `name` and `removed`. A complete copy includes the surface, text, agent, selection and button colors. It also includes `twist` for the effort gradient and, where needed, `alpha`, `contrast` and `extra` for translucent layers, Increase Contrast and additional control colors.
- `textFace`, `headFace` and `monoFace` take font family names. Set `capitals`, `headScale` and `underline` for headings. Set `corner` to `round`, `cut` or `painted`. A `radius` of zero gives square corners. `frame` and `strand` are in points, `strandDash` is an array of dash and gap lengths, and `turn` is in seconds.
- For `texture`, choose `none`, `grain`, `scanlines`, `grid`, `halftone`, `dots`, `fiber` or `fineGrain`. For `decor`, choose `none`, `swatches`, `glow` or `vignette`. For `mark`, choose `none`, `stripe`, `ticks`, `brackets`, `doubleRule` or `bar`.
- `lift` takes a shadow such as `{"color":"#161C27","alpha":0.3,"x":3,"y":4}`. `echo` takes up to two such offsets for headings. Each can also set `darkColor` and `darkAlpha`.

Expand a warning in Appearance to see which file needs attention. Unknown fields are ignored. If a font is missing or lacks Russian letters, Helix uses the default face. You can still choose a theme that falls below 4.5:1 contrast. While you fix invalid JSON, an open app keeps the last working version. Removing a selected file switches that choice to Instrument and keeps the other half of a system pair.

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
