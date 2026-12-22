# Panel customization, first wave

Mockup: [index.html](index.html). Click, drag and switch themes in it.

## Sidebar

- **Needs You** lists chats with an open question or approval, with the question itself under the title. **Running** lists chats at work. Both are shortcuts: the chat also stays in its own group, so nothing jumps while you read the list. An empty one is not drawn. Needs You is on by default, Running is off.
- **Customize** (the button beside Add Section, the View menu, a group's shortcut menu) turns the list itself into an editor: drag to reorder, the eye hides a group, Row height is Comfortable (30 pt) or Compact (25 pt). Each change is saved at once. Restore Defaults resets order, visibility and row height, and keeps sections with their icons.
- **Hidden groups** are never lost: a row at the end says how many are hidden, with a mint dot when one of their chats has news, search still finds their chats, and Needs You still shows them.
- **A section** has a name, one of 12 icons and one of 6 colors from the theme. Amber is left out because it means "needs you". Only the icon is colored. A new section has no icon, and choosing the current one again removes it.

## Right panel

- Activity, Changes, Memory and Usage are tabs of one panel. Changes appears only in a chat with a project.
- Tabs can be reordered and hidden, but one always stays. When they don't fit, only the selected tab shows its name.
- Width is 320–560 pt, dragged at the edge. A double click restores 376. The chat keeps at least 416 pt.
- Each chat remembers its tab. A hidden tab opened from a menu shows for that visit. The panel stays open from chat to chat unless it would cover the chat or the browser is open. Under an open browser only Activity fits.

## Build

1. `Layout.swift`: order, hidden groups, row height, tabs, tab per chat (last 200) in `layout.json`, saved before it is shown, with an unreadable file kept aside as `sections.json` does. Icon and color are optional fields in `sections.json`. No database change.
2. `Sidebar.swift`: groups drawn in the saved order, smart groups, editor, section popover.
3. `Inspector.swift`, `Session.swift`, `Window.swift`: four tabs, tab per chat, resizable width.
4. Checks: `check-sections.sh` extended with order, hiding, old files and tab memory; captures in every theme; `ui.sh`; one Opus review.

Drag also works from the keyboard and VoiceOver through Move Up and Move Down. Reduce Motion turns the reorder animation off.
