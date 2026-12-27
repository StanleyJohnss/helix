# Panel customization, first wave

The [first mockup](index.html) shows the original layout. The app now puts custom sections first and moves pending chats into Needs You.

## Sidebar

- **Needs You** temporarily holds chats with an open question and shows it below the title. The row moves back after the last response. Reduce Motion makes both moves instant. Hiding Needs You keeps each chat in its usual group. **Running** is an optional shortcut for chats at work. Both groups disappear when empty.
- **Customize** (the button beside Add Section, the View menu, a group's shortcut menu) turns the list itself into an editor: drag to reorder, the eye hides a group, Row height is Comfortable (30 pt) or Compact (25 pt). Each change is saved at once. Restore Defaults resets order, visibility, built-in markers and row height. Custom sections keep their icons and colors.
- **Hidden groups** are never lost: a row at the end says how many are hidden, with a dot in the accent color when one of their chats has news, search still finds their chats, and Needs You still shows them.
- **A section** has a name, one of 12 icons and one of 6 colors from the theme. Amber is left out because it means "needs you". A new section starts with a dot. Picking the current icon again restores the dot in the chosen color.

## Right panel

- The panel has Activity, Changes and Memory tabs. Changes appears only in a chat with a project. Usage opens in a separate sheet.
- Tabs can be reordered and hidden, but one always stays. When they don't fit, only the selected tab shows its name.
- Width is 320–560 pt, dragged at the edge. A double click restores 376. The chat keeps at least 416 pt.
- Each chat remembers its tab. A hidden tab opened from a menu shows for that visit. The panel stays open from chat to chat unless it would cover the chat or the browser is open. Under an open browser only Activity fits.

## Build

1. `Layout.swift`: order, hidden groups, row height, tabs, tab per chat (last 200) in `layout.json`, saved before it is shown, with an unreadable file kept aside as `sections.json` does. Icon and color are optional fields in `sections.json`. No database change.
2. `Sidebar.swift` draws groups in their saved order. `SidebarSections.swift` and `SidebarRows.swift` handle section controls, chats and projects.
3. `Inspector.swift` draws the tabs, `SessionInspector.swift` restores the selection for each chat and `Window.swift` handles panel width.
4. Checks: `check-sections.sh` extended with order, hiding, old files and tab memory; captures in every theme; `ui.sh`; one Opus review.

Drag also works from the keyboard and VoiceOver through Move Up and Move Down. Reduce Motion turns the reorder animation off.
