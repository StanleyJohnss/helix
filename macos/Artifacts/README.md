# Interactive replies

Use `artifact` to put a working web page or native visualization in a reply. **Expand** opens the same object in a larger view. Changes stay local. The service validates the manifest, assigns an ID and revision, and adds the entry point (`webkit.html` or `native.<type>`), empty `resources`, `state_version` 1 and export formats.

## Authoring

Every manifest has `type`, `title`, `description` and `data`. Describe the important relationship in words for readers who cannot see the graphic. Labels are plain text. Supply sample values for mockups. The model can request the full set of shapes and limits through `help` with `{"name":"artifact"}`.

### Custom HTML, CSS, JavaScript and SVG

Supply a full document or a fragment in `data.html`. It can include inline styles, scripts, SVG or canvas. Optional `data.css` loads before the markup and `data.js` runs after it. Embed assets as data URLs. No package installation or external hosting is needed.

```json
{
  "type": "html",
  "title": "Circle size",
  "description": "Drag the slider to change the circle’s radius.",
  "data": {
    "html": "<svg viewBox='0 0 240 100' width='100%' height='150'><circle cx='120' cy='50'/></svg><label>Radius <input type='range' min='5' max='50'></label> <output></output>",
    "css": "body { text-align: center; padding: 12px } circle { fill: #3867cd } @media (prefers-color-scheme: dark) { circle { fill: #90b1ff } }",
    "js": "const slider = document.querySelector('input'); slider.value = helixArtifact.state.r ?? 25; function draw() { document.querySelector('circle').setAttribute('r', slider.value); document.querySelector('output').value = slider.value } slider.oninput = () => { draw(); helixArtifact.save({r: +slider.value}, 'Radius ' + slider.value) }; draw()"
  }
}
```

WebKit follows the Helix theme through `prefers-color-scheme`. Use responsive widths and natural document height. The inline card follows content changes with an animation unless Reduce Motion is on. A tall page scrolls inside the card. Viewport-relative heights such as `100vh` size content against the current preview. **Expand** and **Done** move one live page between the chat and the larger view, preserving its controls and scripts.

HTML previews in side panel tabs share the workspace’s pool of live document views. When the pool fills up, a hidden preview can reopen from its saved state. A preview that received pointer, keyboard or form input stays live so unsaved edits survive.

Read `window.helixArtifact.state` on load. It starts as `{}`. Use `helixArtifact.save(object, optionalLabel)` to restore JSON view data on reopening the chat. Keep the label short, plain text and suitable for the next user message. **Add selection to chat** inserts the title and label in the composer. Without a label the menu offers **Add title to chat**. **Reload preview** restarts the page with its saved state. **Reset** returns it to the initial view.

### Native templates

```json
{
  "type": "chart",
  "title": "Walking distance",
  "description": "The longest walk was on Wednesday.",
  "data": {
    "xAxis": "Day",
    "yAxis": "Distance",
    "unit": "km",
    "labels": ["Mon", "Tue", "Wed"],
    "series": [{"name": "Walked", "values": [3, 2.5, 6]}]
  }
}
```

| Type | Data | Interaction |
| --- | --- | --- |
| `chart` | 1–512 labels and 1–8 named numeric series with one value per label. Optional `unit`, `xAxis` and `yAxis`. | Choose the series and inclusive range. Select a point by clicking the plot, using the arrow buttons or choosing a row in the expanded table. |
| `diagram` | 1–24 nodes with `id`, `label` and `detail`. Up to 96 directed edges with `from` and `to` IDs. | Pick a numbered node from the diagram, menu or expanded list. Incoming and outgoing links jump to their neighbors. |
| `simulation` | `parameter`, `min`, `max`, `step`, `initial`, `base`, `steps` and `formula`. Optional `unit`, `xAxis`, `yAxis` and `outputUnit`. | Adjust the parameter and select a time. Replay, pause or reset locally. The expanded table and CSV retain full computed precision. |
| `mockup` | Up to eight fields with `label` and `value` and 1–6 actions with `label` and `result`. | Edit local fields and press a button to display its sample result. Actions cannot perform real operations. |

The simulation uses integer samples from 0 through `steps` (1–365). The parameter grid allows 1–1,000 intervals. `linear` computes `base + p × t`. `compound` computes `base × (1 + p / 100)^t`. `projectile` computes `max(0, base + p × t − 4.905 × t²)` in metres with seconds and initial speed in m/s. Use `html` for other physical models.

## State and privacy

The service stores `{artifact_id,revision,manifest,state}`. Each view update sends only `artifact_id`, `revision` and `state` through `artifact_state`. Empty state selects defaults. Version 1 uses zero-based indices.

| Type | View state in addition to `version: 1` |
| --- | --- |
| HTML | `value` (JSON object), optional `selection` (up to 512 UTF-8 bytes) |
| Chart | `series`, `start`, `end`, `index` |
| Diagram | `node` |
| Simulation | `tick` (parameter grid index) and `index` (time) |
| Mockup | `fields` and optional `action` |

The service checks the revision and bounds before saving. The client checks them again when loading. An incompatible state opens at the initial view with a warning. Reset saves the initial selection. A damaged manifest shows a readable summary and retry button. Local controls do not make provider requests. **Add selection to chat** inserts a description into the composer for review. It leaves out edited mockup values.

The web renderer uses a dedicated nonpersistent WKWebView. Its sandboxed frame has an opaque origin. The content policy, a WebKit rule list and a disabled WebRTC block external resources and connections. An exported page has only the content policy, so open exports of untrusted pages with care. The preview has no chat tools, personal browser profile or file picker. A WebKit observer in an isolated script world forwards size, error and view-state updates and signals when someone interacts with the page. The interaction signal contains no typed text or pointer coordinates. The Rust and Swift validators allow up to 4 MiB per HTML manifest and 128 KiB per saved view. Native templates retain their limits of 128 KiB and 8 KiB. Edits may be saved locally with the chat. Use sample data and never enter credentials.

## Export and verification

Open **Options and export** on the card. Custom pages export to interactive HTML or PNG. HTML keeps the original program and omits local edits. PNG captures the visible preview, including any edits on screen. Review the contents before sharing.

Native templates also export PNG and interactive HTML with the selected view. SVG is available for plots and diagrams. CSV contains the selected chart series and range or the full simulation at the chosen setting. It quotes text and neutralizes spreadsheet formula prefixes. Every native mockup export substitutes the original sample fields for private edits.

Standalone HTML uses a sandboxed frame. Native exports permit only the fixed renderer by hash. Custom pages run the same self-contained program as the live preview. Neither format has a bridge back to Helix.

From the repository root, run `macos/Artifacts/Tests/verify.sh` on macOS with Xcode. The check restores synthetic selections, exercises a live page, renders 15 exports and verifies five interactive HTML documents in ephemeral WebKit. It probes isolation with a test-only URL scheme. The Rust validation check runs with the service tests. To inspect the generated files, pass a fresh temporary directory as the script’s only argument. The checks use no live account, external service or system permission.
