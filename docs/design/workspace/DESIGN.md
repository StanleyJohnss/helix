# Workspace

The [Workspace panel](../../../macos/Workspace/README.md) holds files, task diffs, terminals and web pages beside the chat. Astra can show files and pages there. Automated browsing runs in a separate window with its own tabs and selection.

## Principles

- The file on disk is the document. There is no import, private copy or proprietary format. An edit rewrites only what changed and keeps the rest of an Office package byte for byte.
- Every place has an address. Reading, search, citations, comments, selections and changes all use it.
- The document editor records each state of a file it opens. Undoing is also a version. Data Studio reads windows of rows without copying the dataset into version history.
- Astra never needs the panel. Reading, search and editing run in the service, so background work continues with the interface closed. Only `show` touches the panel, and it never takes focus from a user who is typing or reading something else.
- Say what a format can't do. A page that is only approximated (complex Word layout, some PowerPoint effects) is labeled and opens in the original app with one click.

## Addresses

`helix-doc:///absolute/path#location`, percent-encoded. In tool calls the location is a plain string.

| Format | Location |
| --- | --- |
| PDF, scan | `page=3`, `page=3&rect=0.1,0.2,0.5,0.1` (fractions of the page, origin top left) |
| Word | `p=12`, `p=12-15`. Counts body blocks from 1. A table is one block. `p=12&cell=2,3` is row 2, column 3 of the grid, so a merged cell counts every column it covers. A table inside a cell belongs to that cell |
| Word, outside the body | `header=1&p=2`, `footer=1&p=1`, `note=3`, with `cell=` as above. Headers and footers count in the order the sections name them. `note=3` is the note the body marks `[^3]`, footnote or endnote. `read`, `search` and `compare` cover them. `edit` replaces their text with `{at, text}` and refuses inserts, deletes and `find`. The viewer shows only the last section's default header and footer, so places in other ones open the file without a highlight |
| Excel, CSV | `cells=Sheet1!B2`, `cells=Sheet1!B2:D5` |
| PowerPoint | `slide=3`, `slide=3&shape=5` (the shape ID in the file) |
| Text, code, Markdown, HTML source | `line=10`, `line=10-20` |
| Image | `rect=0.1,0.2,0.5,0.1` |
| 3D model | `part=lid`, `part=lid&face=lid.top`, `param=wall`, `view=top` or `view=35,30` (degrees around and up) |
| Web page, live HTML | `text=…` |

Any location may add `&text=…`, the quoted words to highlight inside it. If a file changed, the quote is used to find the place again.

## Models

`crates/documents` turns bytes into a JSON model for the viewer and into plain text with locations for Astra. Sizes are points, colors `#rrggbb`, indices in locations are 1-based. Absent fields mean the default. Image `src` is the name of a file in the document's `media` folder. A table cell has `col`, its grid column, when that differs from its position in the row.

```text
run   = {t, b?, i?, u?, s?, code?, color?, hl?, size?, font?, link?, sup?, sub?, img?:{src,w,h,alt?}, mark?}
        mark is what `read` prints for a note, picture, equation or labelled drawing; the viewer keeps such a run whole and sends mark in its place
docx  = {kind:"docx", page:{w,h,top,right,bottom,left}, blocks:[block], header?:[block], headerPart?, footer?:[block], footerPart?, notes?:[{n,runs}], approximate?:[text]}
block = {i, type:"p"|"h"|"li"|"table"|"break", level?, marker?, align?, indent?, before?, after?, fill?, runs?,
         widths?:[pt], rows?:[[{blocks:[block], col?, colspan?, rowspan?, fill?}]]}
pptx  = {kind:"pptx", w, h, slides:[{n, hidden?, title?, fill?, src?, notes?, shapes:[shape]}], approximate?:[text]}
shape = {id, name, type:"text"|"image"|"table"|"chart"|"other", x,y,w,h, rot?, geom?, fill?, line?:{color,w}, src?, valign?:"t"|"ctr"|"b",
         paragraphs?:[{align?, level?, marker?, runs}], rows?, inherited?, chart?}
xlsx  = {kind:"xlsx"|"csv", styles:[{b?,i?,u?,color?,fill?,align?,valign?,wrap?,border?,size?}], sheets:[sheet]}
sheet = {name, hidden?, rows, cols, widths?:{"3":pt}, heights?, merges?:["A1:B2"], freeze?:{rows,cols}, charts?:[chart],
         window:[firstRow,lastRow], cells:{"B2":{v, t:"n"|"s"|"b"|"d"|"e", text, f?, s?, stale?}}}
chart = {type:"bar"|"column"|"line"|"area"|"pie"|"scatter", title?, at?, x?,y?,w?,h?, labels:[text], series:[{name,values:[n|null]}]}
text  = {kind:"text", language, markdown?:true, html?:true, text, lines, truncated?}
```

`open` returns the first 400 rows of each sheet. `document.cells` returns further windows. The service keeps up to four workbooks ready for a minute after the last window, within about 256 MiB, and reads a file again when it changes.

## Changes

A list of changes applies together or not at all. All locations refer to the file before the edit.

```text
{at, text}            Replace the text of a paragraph, shape, table cell or line range. Formatting shared by the whole paragraph stays.
{at, insert:"after"|"before", text}   New paragraphs or lines. In Word and PowerPoint the text may use Markdown for headings, lists, bold and italic.
{at, delete:true}
{at:"cells=…", value}  A string, number, boolean or null. With a range, `values` is a two-dimensional array.
{at:"cells=…", formula}
{find, replace, all?}  Exact text. Without `all`, more than one match is an error.
```

After a cell edit, dependent formulas are recalculated for the functions Helix knows. A cell it can't recalculate keeps `stale:true` and the workbook asks Excel to recalculate on open. Helix never shows an outdated number as current.

`compare` returns `[{at, change:"changed"|"added"|"removed", before?, after?, label, revert?:change}]`. `revert` is present when that one difference can be undone alone.

## Service

State lives in `documents/<id>/` of the data directory, where `id` is a digest of the canonical path. `state.json` holds the path, versions and comments. `blobs/<sha256>` holds contents once. There is no database migration.

A `state.json` whose JSON or version list is unusable is copied to `state.json.corrupt` (then `.corrupt.2` and on) and replaced by one rebuilt from the blobs that still match their digest. Rebuilt versions have `author:"recovered"` and `at:0`, because nothing proves when, by whom or in what order they were made. The file on disk names the current one. They are never pruned and don't count toward the limits. Comments, title, address and path are carried over when they still parse; review marks are not. A whole file with any other field this build can't read is refused and left as it is, and an unknown `kind` is read again from the file. Recovered ids are `r-` and the start of the digest. `document.open` then carries `document.notice` once.

`version = {id, at, author:"user"|"astra"|"outside"|"recovered", note?, run?, thread?, digest, bytes}`. Opening in the editor records the current contents. An edit first records an outside change it finds. Up to 100 versions and 512 MiB per file are kept. The last version the user has reviewed and the contents Helix has just replaced are never dropped, even over the limit.

`comment = {id, at_place, quote?, text, author:"user"|"astra", at, state:"draft"|"sent"|"resolved", replies:[{author,text,at}], thread?}`

| Command | Input and reply |
| --- | --- |
| `document.open` | `{path, version?}` → `{document, model?, comments, versions}`. PDF, images and unknown formats have no model. `document = {id,path,name,kind,size,modified,version,reviewed?,editable,reason?}` |
| `document.state` | `{path}` → the same without `model`. Records an outside change. |
| `document.cells` | `{path, sheet, from, to}` → `{cells, window}` |
| `document.edit` | `{path, base, changes, thread?}` → `{document, versions}`. A `base` that is not the current version fails with `document changed`. |
| `document.compare` | `{path, from, to?}` → `{differences, from, to}` |
| `document.review` | `{path, version}` marks changes as kept. |
| `document.restore` | `{path, version, base?}` writes an earlier version as a new one. A `base` that is not the current version fails with `document changed`. |
| `document.comment` | `{path or url, title?, op:"add"|"edit"|"delete"|"resolve"|"reopen"|"sent", id?, ids?, at?, quote?, text?, thread?}` → `{comments}` |
| `document.comments` | `{path or url}` → `{comments}` |
| `document.search` | `{path, query, limit?}` → `{matches:[{at,text}]}` |
| `document.solid` | `{path, version?, set?}` → `{title, folder, parts, params, stress, moves}`. Each part names a mesh file in `folder` (`HXM1`, see `crates/cad/src/shade.rs`), its pose, material and mass. `set:{wall:3}` tries values without writing them, and `version` reads an earlier version, here and below. A parameter that is tried has the file's number in `saved`. |
| `document.check` | `{path, version?, set?}` → `{warnings, prints, fits, bill, marks, folder}` |
| `document.stress` | `{path, case?, version?, set?}` → `{part, case, peak, safety, deflection, warnings, file, folder}` |
| `document.motion` | `{path, op:"start"|"step"|"push"|"grab"|"release", part?, at?, direction?, to?, seconds?}` → `{poses, values, moving, time}`. `start` also takes `version?` and `set?` and adds `notes` and `stability`. |
| `document.export` | `{path, to, part?, version?, set?, replace?}` → `{path, bytes, faceted?, note?}`. The extension picks STL, 3MF, STEP or GLB. `faceted` lists parts that STEP gets partly as flat facets. An existing file is replaced unless `replace` is false. |
| `document.recent` | `{}` → `{documents:[{path,name,kind,at}]}` |

`send`, `chat.start`, `steer` and `followup.queue` accept `context:[{path or url, title, at, quote?, comment?, id?}]`, up to 32 items and 128 KiB. A message with context may have empty text. It is stored with the message event as `data.context` and given to the model as quoted material with links, apart from the user's own words.

## Tool

`document` is one tool with a short description. Details are in `help`.

`read {path, at?}`, `search {path|paths|folder, query}`, `show {path|url, at?, note?}`, `edit {path, changes, note?}`, `create {path, content}`, `image {path, at?}` (see the page itself), `comments {path}`, `reply {path, id, text, resolve?}`, `versions {path}`, `restore {path, version}`. Results carry `link` values that Astra puts in its answer beside a claim. Scanned pages are recognized with Apple Vision and marked `ocr`. The recognizing helper runs in a process group that ends with its request, so Stop and a service shutdown leave nothing behind, and the helper exits by itself if the service is killed.

`create` takes Markdown for Word and Markdown or text files, `{sheets:[{name, rows:[[…]], widths?}]}` for Excel, where a string that starts with `=` is a formula, and `{slides:[{title, body?, notes?, table?, image?}]}` for PowerPoint. `body` is Markdown.

`show` sends `{surface:"workspace", action:"show", path or url, at, note, thread}` to the interface. It does not take the input lease that browser and Mac control use, and it succeeds with `shown:false` when no interface is connected.

For 3D models there are also `check {path, set?}`, `simulate {path, case?, seconds?, set?}`, `export {path, to, part?, replace?}` and more views for `image`. The model format is explained by `help {name:"document", topic:"hcad"}`, not in the prompt.

## Data Studio

Open a CSV, TSV, Parquet, JSONL, NDJSON, log or SQLite file (`.db`, `.sqlite`, `.sqlite3`) with ⌘O, drop it on the panel or follow a file link in chat. Data Studio reads the rows in view. While a large file is indexing, you can see its first rows. The final row count appears above the table.

- Press ⌘F to filter all columns. Choose a column next to the search field to narrow that column too. Clear the field or remove a filter to undo it.
- Click a sort arrow to change order. Shift-click another arrow to sort ties by a second column. Drag a header edge to resize a column. Double-click a cell to read its full value.
- Select a column by name and click **Profile** for its type, missing values, common values and distribution across the current result. Use the menu below the grid to choose a SQLite table or view, or to tell Helix whether a delimited file has a header.
- In the original table, row numbers follow the file. A link to the header row opens it as data so you can select its values. Filtered, sorted and SQL results have their own row numbers.
- Open **SQL** and press ⌘Return to run a read-only query. SQLite uses its own table names. For other files, query `data`, for example `SELECT city, count(*) FROM data GROUP BY city`. **Table** returns to the original rows. **Stop** cancels a long operation.
- Drag across cells or Shift-click to extend a selection. **Ask Astra** adds the file path, current query or filters, selected fields, column statistics and a sample of the first rows to the message draft. With no selection, it samples the result. Review the chip before sending the message.

For CSV, TSV, JSONL, NDJSON and log files, **Editor** opens the full document with its comments and version history. Editing uses the source rows in file order. The existing size limits for editing still apply. **Data Studio** returns to the read-only grid once edits have been saved.

## 3D models

A `.hcad` file stores named values, part operations, joints and loads in JSON. `crates/cad-schema` parses the file and updates parameter values in place. A slider or an edit at `param=wall` works with versions, Undo and Compare as for any text file. The document library compares the source alone. The service uses `crates/cad` to include dimensions and mass whenever both versions build. STL, 3MF, OBJ, glTF, GLB and basic STEP files open too, without parameters.

The panel draws with Metal (`macos/Workspace/Solid*.swift`). The service builds the shape and leaves meshes in a cache folder; only parts that changed are loaded again. One request runs at a time, and values that change meanwhile go with the next one. A slider writes the file once, when it is let go. Physics runs in the service and the panel asks for one step per frame. Pictures for Astra come from a renderer in Rust, so they need no window.

Choose **Measure** and click two points or use the keyboard. Option and an arrow key move the cross from the center of the view. Add Shift for one-point steps. Return picks a point, and Escape ends measurement. The arrow keys alone still turn the model.

Stress figures are linear estimates for solid or evenly filled parts. Threads, gear flanks, lofts and sweeps are faceted in STEP.

## Panel

Documents, web pages, artifacts, task diffs and terminals share one tab strip. A blank tab searches names in the chat’s working folder and linked folders. WebKit starts on navigation. A document, terminal or Changes tab chosen from the start page replaces the blank tab. Files can also be dropped on the panel or opened with ⌘O.

The Changes tab follows the current chat, project and worktree. A card selects the task and, optionally, a file in that scope. A terminal keeps its original shell and directory when the user changes chats. Only file tabs are restored after restart.

A document has one quiet toolbar: position ("Page 3 of 12", "Budget · B2:D5"), find, zoom, comments, versions and a menu. Selecting anything shows a small bar beside the selection: **Ask Astra**, **Comment**, **Copy**. **Ask Astra** puts a chip with the place in the message field and focuses it. **Comment** opens an inline note. Draft comments collect in a tray: "3 comments · Send to Astra".

With a document focused, press ⌘F to search. Press it again to select the query. Return and Shift-Return step through matches. Escape closes search and returns to the field you left. For live HTML, **Source** searches the displayed code, including comments. Switching back counts only matches on the rendered page.

When Astra has changed an open file since the user last reviewed it, a bar says "Astra changed 4 places" with previous and next, **Review**, **Undo** and **Keep**. Changed places are marked in the document. **Undo** restores the version from before Astra's work.

If the user is busy in the panel, `show` adds the tab with a dot in the accent color instead of switching to it.

The twelve tabs used last keep their views, six while the Mac is short of memory, so switching between them redraws nothing. An older tab drops its view and keeps its place, zoom, sheet, selection and search for the next one. One or two empty viewer pages wait loaded, so an older page tab only sends its document. Typed words are saved first. A tab keeps its view while it holds words the file doesn't have, a PDF whose form was clicked or password entered, or a live page that was typed into.

## Viewer

Word, Excel, PowerPoint, Data Studio, text, code, Markdown and images are drawn by one local page in `macos/Workspace/Viewer` without network access. The page loads `data.js` and `data.css` only on opening a dataset. PDF uses PDFKit. Live HTML files run in their own page with access to their folder. Other formats use Quick Look.

```text
Swift → page   workspace.load(model, options)  options = {theme, editable, comments, at?, media}
               workspace.show(at)  workspace.theme(theme)  workspace.comments(list)  workspace.changes(differences)
               workspace.find(query, step) → {count, index}  workspace.zoom(scale)  workspace.cells(sheet, payload)
page → Swift   {type:"ready"} {type:"selection", at, text, rect:{x,y,w,h}} (at is null when cleared)
               {type:"edit", changes} {type:"comment", id, rect} {type:"cells", sheet, from, to}
               {type:"position", at, label} {type:"link", url} {type:"change", index}
```

Messages arrive at the handler `workspace`. Media loads from `helix-media://document/<name>`.
