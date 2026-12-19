# Interactive replies

The model calls `artifact` with one JSON object. The service validates the object, assigns an ID and revision and records it with the run. It adds a fixed `entrypoint` (`native.<type>`), empty `resources`, `state_version` 1 and the list of permitted `exports`. The chat uses `ArtifactView(artifact:onState:onFollowUp:)` with the corresponding record. The renderer cross-checks the metadata against its own fixed templates.

## Authoring

Every manifest has `type`, `title`, `description` and `data`. Describe the important relationship in words for readers who cannot see the graphic. Labels are plain text. Supply sample values for mockups. The model can request the full set of shapes and limits through `help` with `{"name":"artifact"}`.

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

The simulation uses integer samples from 0 through `steps` (1–365). The parameter grid allows 1–1,000 intervals. `linear` computes `base + p × t`. `compound` computes `base × (1 + p / 100)^t`. `projectile` computes `max(0, base + p × t − 4.905 × t²)` in metres with seconds and initial speed in m/s. Additional physics models and custom programs are outside this schema.

## State and privacy

The service stores `{artifact_id,revision,manifest,state}`. Each view update sends only `artifact_id`, `revision` and `state` through `artifact_state`. Empty state selects defaults. Version 1 uses zero-based indices.

| Type | View state in addition to `version: 1` |
| --- | --- |
| Chart | `series`, `start`, `end`, `index` |
| Diagram | `node` |
| Simulation | `tick` (parameter grid index) and `index` (time) |
| Mockup | `fields` and optional `action` |

The service checks the revision and bounds before saving. The client checks them again when loading. An incompatible state opens at the initial view with a warning. Reset saves the initial selection. A damaged manifest shows a readable summary and retry button. Local controls do not make provider requests. **Add selection to chat** inserts a description into the composer for review. It leaves out edited mockup values.

The Rust and Swift validators cap manifests at 128 KiB and view state at 8 KiB. Native SwiftUI draws fixed primitives and runs bounded calculations. It accepts no HTML, CSS, JavaScript, file references or native commands from the model. Mockup edits are saved locally with the chat. Use sample data and never enter credentials.

## Export and verification

Open **Options and export** on the card. PNG exports a clean snapshot. SVG is available for visual plots and diagrams. CSV contains the selected chart series and range or the full simulation at the chosen setting. It quotes text and neutralizes spreadsheet formula prefixes. HTML embeds all original data and the current selection so the reader can change it offline. Every export substitutes the original sample fields for private mockup edits. Review the original data before sharing.

Standalone HTML runs one fixed script in a sandboxed frame. Its content security policy permits that script by hash and denies external loads and connections. All model strings are decoded from JSON and displayed as text. The native browser profile and service bridge are absent.

From the repository root, run `macos/Artifacts/Tests/verify.sh` on macOS with Xcode. The check restores synthetic selections, renders 13 exports and verifies the four interactive HTML documents in ephemeral WebKit. It probes isolation with a test-only URL scheme. The Rust validation check runs with the service tests. To inspect the generated files, pass a fresh temporary directory as the script’s only argument. The checks use no live account, external service or system permission.
