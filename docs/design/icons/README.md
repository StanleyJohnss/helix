# Step icons

The glyphs of run steps in the chat, activity panel and subagent transcripts. Open [index.html](index.html) to see the set; run `python3 build.py` after changing the table.

- **Drawing.** `macos/UI/StepIcons.swift`: a 16 pt grid, 1.4 pt line, round caps. Each kind has a stroke path and an optional fill path.
- **Choosing.** `macos/UI/StepKind.swift` maps the recorded tool, operation, surface and action to a kind. Events saved before surfaces were recorded fall back to their title.
- **States.** Step and group icons stay still. Running steps use the output color. In a collapsed group only the icon changes color, not the heading. Failed steps turn red with a cross in the corner. The row announces the status to VoiceOver.

To add a tool: add a case to `HelixStepKind`, its mapping in `of`, and one art line in `StepIcons.swift`.
