# Helix design directions

Exploration only: nothing here changes the Swift or Rust app. Open [index.html](index.html) through any static server (`python3 -m http.server` in this folder) to compare the three directions side by side. Each mockup is a working window with sample content.

| File | Direction |
| --- | --- |
| [a-instrument.html](a-instrument.html) | A · Instrument |
| [b-night-shift.html](b-night-shift.html) | B · Night shift |
| [c-ledger.html](c-ledger.html) | C · Ledger (recommended) |
| [mock.js](mock.js), [mock.css](mock.css) | Shared structure, sample data and interactions |

## Screens covered

Sidebar with projects and chats, chat with a streamed reply, expandable run log (commands, edits, exit codes, output), composer with project, effort, model picker and context ring, command palette, empty/home state, and one second screen per direction (Schedules for A and C, Settings for B).

Shortcuts in every mockup: `⌘K` palette, `⌘N` or `⌥N` new chat (the browser keeps `⌘N`), `⌘1` / `⌘2` chat and second screen, `⌘\` sidebar, `⌘E` run log, `⌘M` model, `↵` send, `esc` or `⌘.` stop.

## Shared motion rules

- Hover and press feedback: 0 to 90 ms. Popovers and toggles: 100 to 160 ms. Expanding the log: 140 to 220 ms.
- Ease-out curves only. Animate transform, opacity and grid row height. No blur, no backdrop filters, no pulsing.
- Keyboard actions (palette, model switch, navigation) appear without an enter animation or with one under 160 ms.
- Streaming text renders per animation frame at about 420 characters per second; the view follows the bottom only when you are already there.
- `prefers-reduced-motion` turns all of it off.

## A · Instrument

- **Mood:** a precision instrument for agent runs. Dense, exact, calm grey with one pointer colour.
- **Palette:** aluminium `#e9eaec`, panel `#f7f7f8`, ink `#111214`, pointer orange `#ff4f00`; night `#141517`.
- **Type:** Geist 13.5 px; Geist Mono for the log, times, effort and status.
- **Density:** 28 px rows, 236 px sidebar, 760 px reading column.
- **Motion:** 60 / 110 / 150 ms, `cubic-bezier(.2,.8,.2,1)`.
- **Logo, “Strand”:** two strokes that cross twice in a dark tile, one of them orange.
- **Rationale:** reads like instrument output: numbered log rows, exit codes, orange only where state changes. Closest to Linear and Raycast. Risks: the orange is near Claude's coral, and the dev-tool genre is familiar.

## B · Night shift

- **Mood:** the agent that works while you sleep. Spacious and soft.
- **Palette:** plum-black `#150d19` in both themes, rose `#ff8fa3` for actions, dusk `#8f7aa8` for the run timeline. A light “day” variant appears only when chosen in Settings.
- **Type:** Inter Tight 300 for titles, Inter 15 px body, JetBrains Mono.
- **Density:** 32 px rows, 680 px column, 12 to 18 px radii.
- **Motion:** 90 / 160 / 220 ms, `cubic-bezier(.22,1,.36,1)`.
- **Logo, “Coil”:** three tilted loops, a spring seen from the side, fading from back to front.
- **Rationale:** most comfortable for long reading; the run hangs off a timeline rail. Risk: dark default and pill controls sit closer to ChatGPT than the other two.

## C · Ledger (recommended)

- **Mood:** a well-set report. Ruled lines, strong type scale, one accent.
- **Palette:** paper `#f2f0eb`, panel `#fbfaf7`, ink `#16150f`, ultramarine `#2b3bff`; night `#121210` with `#7d88ff`.
- **Type:** IBM Plex Sans 14.5 px, 700 for titles; IBM Plex Mono for data.
- **Density:** 30 px rows, 272 px sidebar, 740 px column, 2 to 3 px radii.
- **Motion:** hover 0 ms, popovers 100 ms, log 140 ms, `cubic-bezier(.25,1,.5,1)`. The composer and primary buttons use hard offset shadows that move on press, with no blur.
- **Logo, “Twisted H”:** two rails and a tilted crossbar in a square ultramarine tile, the ladder of a helix turning. Lowercase `helix` wordmark.
- **Rationale:** the only direction that cannot be mistaken for Codex, ChatGPT or Claude, and the cheapest to render. The request becomes the heading and the run a ruled table. Schedules add a week strip. Risks: hard shadows and large user-message type need restraint natively; check ultramarine contrast on small text in dark mode.

## References

- Linear, 2024 UI redesign: quieter chrome, neutral surfaces, dense lists.
- Raycast: command palette as navigation, no animation on keyboard actions.
- Emil Kowalski, “7 practical animation tips” and “You don't need animations”: under 300 ms, ease-out, press scale, no animation on frequent actions.
- Warp: each command as a block with its own exit status.
- Zed: mono readouts and 120 fps expectations.
- Things 3: whitespace and typographic calm.
- Superhuman: shortcut hints shown in place.
- Swiss print and report typesetting for Ledger.

Mobbin, Dribbble and Godly were not browsed this round. All fonts are under the SIL Open Font License.
